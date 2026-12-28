#!/usr/bin/env python3
"""FSQ-09: reproduce the worktree load and measure the real binary's cost.

Synthetic, disposable corpus (never committed): an unmarked parent holding a
main repository and 0/1/8/81 marked checkouts under ``wt/``, a legitimate tree
with more than 20,000 entries, and a tiny Rust workspace for graph-cache
scenarios. The same measurements run over the CLI (``cognicode``) and over
MCP (``cognicode-mcp`` stdio, JSON-RPC), one fresh process group per timed
run, with hard timeouts and an RSS abort: a scenario that crosses a safety
bound is killed and recorded, never retried harder.

Thresholds were fixed before the first timed run of this essay (see
``scripts/measure/fsq09-results.md`` for the recorded run). The constants
below are those a-priori thresholds; exceeding one is reported as FAIL with
the measured value, never silently retuned.

Counter instrumentation (CGH-333) is opt-in and gated by the process
environment: ``COGNICODE_MEASURE_LOG`` names a JSONL event file and
``COGNICODE_MEASURE_ALLOC=1`` arms the counting allocator in binaries built
with the ``measure-alloc`` feature. Every request writes start, withdrawal
and end events before the server closes, so a producer still active past
the deadline is observed and fails the essay instead of being hidden by a
later inspect/close. With the variable unset the product behaves exactly
as before. The v2 declaration contract still *does not evaluate* graph
pending facts; that is reported as not evaluated, never as a measured
zero.

The quick suite (``--quick``) uses a minimal tree and event/inotify
barriers. The full matrix (0/1/8/81 copies and the >20,000-entry tree) is
kept for integration and traversal changes.

Usage:
    python3 scripts/measure/fsq09_worktree_load.py \
        [--cognicode target/release/cognicode] \
        [--mcp-bin target/release/cognicode-mcp] \
        [--reps 7] [--quick] [--out results.json]
"""
from __future__ import annotations

import argparse
import ctypes
import json
import math
import os
import platform
import queue
import select
import shutil
import signal
import statistics
import struct
import subprocess as sp
import sys
import tempfile
import threading
import time
from pathlib import Path

# --- A-priori thresholds (fixed before measuring; do not retune here) ---
REPS_DEFAULT = 7
TIMEOUT_FIND_S = 30.0
TIMEOUT_TRACE_COLD_S = 60.0
TIMEOUT_BIG_S = 90.0
TIMEOUT_MCP_S = 60.0
RSS_ABORT_MIB = 4 * 1024
CPU_ABORT_S = 120.0
REJECT_P95_MAX_S = 5.0  # the product's own preflight budget (scope admission)
FIND_P50_MAX_S = 2.0
FIND_P95_MAX_S = 5.0
RSS_P95_MAX_MIB = 512
TRACE_COLD_P95_MAX_S = 30.0
TRACE_WARM_P95_MAX_S = 5.0
BIG_P95_MAX_S = 90.0
BIG_RSS_MAX_MIB = 2 * 1024
RETAINED_MAX_MIB = 1024  # above baseline, after cancel + small query settles
ENTRY_LIMIT = 20_000  # the product's admission limit for unmarked trees
REBUILDING = "Rebuilding the graph"
BINARY_VERSION = "0.110.3"
START_DEADLINE_S = 10.0  # a request is expected to enter the handler
CANCEL_END_DEADLINE_S = 10.0  # a withdrawn producer must end within this
KILL_ACTIVE_DEADLINE_S = 10.0  # a CLI producer is expected to start reading
READ_QUIET_S = 0.5  # observation window after the end event for stray reads
MEASURE_LOG_ENV = "COGNICODE_MEASURE_LOG"
MEASURE_ALLOC_ENV = "COGNICODE_MEASURE_ALLOC"

NOT_MEASURABLE = (
    "v2 pending facts (the contract declares graph_coverage_evaluated=false; "
    "never reported as zero); MCP per-request CPU is a process-wide delta "
    "over sequential requests and MCP peak RSS is sampled every 10 ms; "
    "MCP group memory beyond the daemon process is not cgroup-accounted; "
    "allocations are only measured on binaries built with measure-alloc"
)


def percentile_nearest_rank(values: list[float], pct: float) -> float | None:
    if not values:
        return None
    ordered = sorted(values)
    rank = max(1, math.ceil(pct / 100.0 * len(ordered)))
    return ordered[rank - 1]


def cell_stats(runs: list[dict], key: str) -> dict:
    vals = [r[key] for r in runs if r.get(key) is not None]
    return {
        "n": len(vals),
        "p50": statistics.median(vals) if vals else None,
        "p95": percentile_nearest_rank(vals, 95),
        "min": min(vals) if vals else None,
        "max": max(vals) if vals else None,
    }


# --- Opt-in measurement events and request lifecycle (CGH-333) ---

def read_measure_events(path: Path | None) -> list[dict]:
    if path is None or not path.exists():
        return []
    events: list[dict] = []
    try:
        for line in path.read_text(errors="replace").splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                parsed = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(parsed, dict):
                events.append(parsed)
    except OSError:
        return []
    return events


def measure_for_request(events: list[dict], request_id) -> dict | None:
    ends = [e for e in events
            if e.get("event") == "request_end" and e.get("id") == request_id]
    if not ends:
        return None
    end = ends[-1]
    return {
        "ended": True,
        "outcome": end.get("outcome"),
        "alloc_instrumented": bool(end.get("alloc_instrumented")),
        "counters": end.get("counters") or {},
        "elapsed_s": (end.get("elapsed_ns") or 0) / 1e9,
    }


def summarize_measure_log(path: Path | None) -> dict | None:
    events = read_measure_events(path)
    if not events:
        return None
    ends = [e for e in events if e.get("event") == "request_end"]
    if not ends:
        return {"events": len(events), "ended": False}
    summary = measure_for_request(events, ends[-1].get("id"))
    return {"events": len(events), **(summary or {})}


def measure_counters(run: dict) -> dict:
    measure = run.get("measure") or {}
    counters = measure.get("counters") or {}
    alloc_ok = bool(measure.get("alloc_instrumented"))
    return {
        "graph_builds": counters.get("graph_builds"),
        "files_read": counters.get("files_read"),
        "pending_build": counters.get("pending_evaluated"),
        "alloc_count": counters.get("alloc_count") if alloc_ok else None,
        "alloc_bytes": counters.get("alloc_bytes") if alloc_ok else None,
        "alloc_instrumented": alloc_ok if measure else None,
    }


def payload_pending(payload: dict | None) -> tuple[int | None, str | None]:
    """Pending references evaluated by the contract, or why they were not."""
    if not isinstance(payload, dict):
        return None, "no payload"
    if payload.get("graph_coverage_evaluated") is False:
        return None, "not evaluated by the v2 declaration contract"
    coverage = payload.get("coverage")
    if isinstance(coverage, dict):
        pending = coverage.get("pending_references")
        if isinstance(pending, list):
            return len(pending), None
        breakdown = coverage.get("pending_breakdown")
        if isinstance(breakdown, dict) and isinstance(breakdown.get("total"), int):
            return breakdown["total"], None
    if payload.get("graph_coverage_evaluated") is True:
        return None, "coverage pending absent on an evaluated answer"
    return None, "not evaluated by contract"


def attach_payload_pending(entry: dict, payload: dict | None) -> None:
    pending, reason = payload_pending(payload)
    entry["pending_evaluated"] = pending
    if reason is not None:
        entry["pending_not_evaluated_reason"] = reason


def _event_time(event: dict | None) -> int | None:
    if not isinstance(event, dict):
        return None
    value = event.get("t_ns")
    return value if isinstance(value, int) else None


def _withdrawal_before_or_at_end(cancel: dict, end: dict, events: list[dict]) -> bool:
    """Whether a matched withdrawal was observed before (or at) the end event.

    Strict order: work counts as already finished only when the end strictly
    precedes the withdrawal. Equal timestamps count as the withdrawal having
    reached the request; when timestamps are missing the file order decides.
    """
    cancel_t = _event_time(cancel)
    end_t = _event_time(end)
    if cancel_t is not None and end_t is not None:
        return cancel_t <= end_t
    try:
        cancel_idx = max(i for i, event in enumerate(events) if event is cancel)
        end_idx = max(i for i, event in enumerate(events) if event is end)
    except ValueError:
        return False
    return cancel_idx <= end_idx


def request_lifecycle(events: list[dict], request_id,
                      process_alive: bool = True) -> dict:
    """Classify one request from its start, withdrawal and end events.

    Temporal order decides whether the withdrawal reached live work: a
    withdrawal is observed before the end when its timestamp is at or before
    the end timestamp (or the end carries cancelled_flag=true, or the event
    file places it first when timestamps are absent). A request whose work
    ended strictly before a matched withdrawal is late withdrawal over work
    already finished; a request that answers ok after the withdrawal was
    observed is completed_despite_cancel and fails.
    """
    starts = [e for e in events
              if e.get("event") == "request_start" and e.get("id") == request_id]
    cancels = [e for e in events
               if e.get("event") == "request_cancel" and e.get("id") == request_id]
    ends = [e for e in events
            if e.get("event") == "request_end" and e.get("id") == request_id]
    matched = [e for e in cancels if e.get("matched")]
    unmatched = [e for e in cancels if not e.get("matched")]
    observation = {
        "request_id": request_id,
        "started": bool(starts),
        "ended": bool(ends),
        "cancel_events": cancels,
        "matched_cancel": bool(matched),
        "unmatched_cancel": bool(unmatched),
        "start": starts[0] if starts else None,
        "end": ends[-1] if ends else None,
    }
    if not starts:
        classification = "dead_before_start" if not process_alive else "not_started"
    elif not ends:
        classification = "active" if process_alive else "ended_without_record"
    else:
        end = ends[-1]
        outcome = end.get("outcome")
        cancelled_flag = bool(end.get("cancelled_flag"))
        withdrawal_before_end = cancelled_flag or any(
            _withdrawal_before_or_at_end(cancel, end, events) for cancel in matched)
        late_matched_cancel = bool(matched) and not withdrawal_before_end
        if outcome == "cancelled" or (cancelled_flag and outcome != "ok"):
            classification = "cancelled"
        elif outcome == "ok" and withdrawal_before_end:
            classification = "completed_despite_cancel"
        elif outcome == "unfinished":
            classification = "unfinished"
        elif late_matched_cancel:
            classification = "finished_late_withdrawal"
        else:
            classification = "finished"
        observation.update({
            "outcome": outcome,
            "cancelled_flag": cancelled_flag,
            "withdrawal_before_end": withdrawal_before_end,
            "late_matched_cancel": late_matched_cancel,
            "counters": end.get("counters") or {},
            "alloc_instrumented": bool(end.get("alloc_instrumented")),
            "elapsed_s": (end.get("elapsed_ns") or 0) / 1e9,
        })
    observation["classification"] = classification
    return observation


def await_lifecycle(source, request_id, deadline_s: float, until) -> dict:
    """Poll a daemon-like source until `until(observation)` or deadline."""
    deadline = time.monotonic() + max(0.0, deadline_s)
    while True:
        alive = source.is_alive()
        observation = request_lifecycle(source.measure_events(), request_id, alive)
        if until(observation):
            return observation
        if time.monotonic() >= deadline:
            observation["timed_out"] = True
            return observation
        time.sleep(0.005)


def cancel_observation_verdict(observation: dict) -> list[dict]:
    """The checks the cancellation rule applies to one observation.

    Returns plain dicts so the same rule can be exercised by the harness
    tests: an active producer past the deadline, a request that died before
    starting, one whose end was never recorded, or work that answered ok
    after the withdrawal was observed are FAIL; finished, late-withdrawal
    over already finished work, and cancelled pass, each with its own
    classification.
    """
    classification = observation.get("classification")
    checks: list[dict] = []
    if classification == "dead_before_start":
        checks.append({"name": "request started before stop", "ok": False,
                       "detail": "classification=dead_before_start process dead before start"})
    elif classification == "active":
        checks.append({"name": "producer stopped within deadline", "ok": False,
                       "detail": "classification=active producer still working past deadline"})
    elif classification == "not_started":
        checks.append({"name": "request started before stop", "ok": False,
                       "detail": "classification=not_started within deadline"})
    elif classification == "ended_without_record":
        checks.append({"name": "request end observed before deadline", "ok": False,
                       "detail": "classification=ended_without_record"})
    elif classification == "unfinished":
        checks.append({"name": "request lifecycle classified", "ok": False,
                       "detail": "classification=unfinished"})
    elif classification == "completed_despite_cancel":
        checks.append({"name": "withdrawal observed before end must not answer ok",
                       "ok": False,
                       "detail": "classification=completed_despite_cancel "
                                 "(request answered ok after the withdrawal was observed)"})
    else:
        detail = f"classification={classification}"
        if classification == "finished_late_withdrawal":
            detail += " (end strictly preceded the matched withdrawal)"
        checks.append({"name": "request lifecycle classified",
                       "ok": classification in ("finished", "cancelled",
                                                "finished_late_withdrawal"),
                       "detail": detail})
    return checks


def withdrawal_cell_checks(observation: dict) -> list[dict]:
    """Strict checks of the cancellation cell.

    The cell passes only when the withdrawal reached a live request and the
    request ended because of it (classification cancelled). If the request
    finished before the withdrawal was processed, the cell fails explicitly
    instead of passing as if cancellation had been observed.
    """
    final = observation.get("final") or {}
    start = observation.get("start") or {}
    classification = final.get("classification")
    checks = [
        {"name": "request start observed before withdrawal",
         "ok": bool(start.get("started")) and classification != "dead_before_start",
         "detail": f"start={start.get('classification')}"},
        {"name": "request still in flight when withdrawal sent",
         "ok": not observation.get("ended_before_withdraw", True)
         and classification not in ("finished", "finished_late_withdrawal",
                                    "completed_despite_cancel"),
         "detail": f"ended_before_withdraw={observation.get('ended_before_withdraw')} "
                   f"pre_cancel={observation.get('pre_cancel_classification')} "
                   f"classification={classification}"},
        {"name": "withdrawal event recorded for request",
         "ok": bool(observation.get("cancel_recorded")),
         "detail": f"events={len(final.get('cancel_events') or [])}"},
        {"name": "withdrawal matched the live request",
         "ok": bool(observation.get("cancel_matched")),
         "detail": f"matched={observation.get('cancel_matched')}"},
        {"name": "request ended by cancellation",
         "ok": classification == "cancelled",
         "detail": f"classification={classification} outcome={final.get('outcome')}"},
    ]
    checks.extend(cancel_observation_verdict(final))
    return checks


def settle_rss(daemon, max_wait_s: float = 2.0, interval_s: float = 0.05,
               tolerance_mib: float = 1.0) -> tuple[float | None, float, bool]:
    """Poll RSS until two consecutive transitions stay within tolerance.

    Bounded settle observation (not an unbounded sleep): returns the last
    reading, time waited, and whether the bounded stability criterion was
    met. When it was not, the caller records the wait as not settled.
    """
    previous = daemon.rss_now_mib()
    if previous is None:
        return None, 0.0, False
    deadline = time.monotonic() + max(0.0, max_wait_s)
    waited = 0.0
    stable_streak = 0
    while time.monotonic() < deadline:
        time.sleep(interval_s)
        waited = min(max_wait_s, waited + interval_s)
        current = daemon.rss_now_mib()
        if current is None:
            return None, waited, False
        if abs(current - previous) <= tolerance_mib:
            stable_streak += 1
            if stable_streak >= 2:
                return current, waited, True
        else:
            stable_streak = 0
        previous = current
    return previous, max_wait_s, False


def proc_cpu_s(pid: int) -> float | None:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        tail = stat[stat.rfind(")") + 2:].split()
        utime = int(tail[11])
        stime = int(tail[12])
        clk = os.sysconf("SC_CLK_TCK")
        return (utime + stime) / clk
    except (OSError, ValueError, IndexError):
        return None


def environment_snapshot() -> dict:
    uname = platform.uname()
    mem_total_kib = None
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal:"):
                mem_total_kib = int(line.split()[1])
                break
    except (OSError, ValueError, IndexError):
        pass
    return {
        "platform": platform.platform(),
        "system": uname.system,
        "release": uname.release,
        "machine": uname.machine,
        "cpu_count": os.cpu_count(),
        "mem_total_gib": (round(mem_total_kib / 1024 / 1024, 1)
                          if mem_total_kib else None),
        "python": platform.python_version(),
    }


def inotify_open_watch(directory: Path) -> tuple[int | None, object | None, str | None]:
    """Watch opens under `directory` (Linux inotify); no sleep involved."""
    try:
        libc = ctypes.CDLL(None, use_errno=True)
        fd = libc.inotify_init1(os.O_CLOEXEC)
        if fd < 0:
            return None, None, "inotify_init1 failed"
        if libc.inotify_add_watch(fd, os.fsencode(directory), 32) < 0:  # IN_OPEN
            os.close(fd)
            return None, None, "inotify_add_watch failed"
        return fd, libc, None
    except (OSError, AttributeError) as exc:
        return None, None, f"inotify unavailable: {exc}"


def drain_inotify(fd: int, libc) -> set[str]:
    opened: set[str] = set()
    while select.select([fd], [], [], 0)[0]:
        buf = os.read(fd, 65536)
        start = 0
        while start < len(buf):
            _, mask, _, size = struct.unpack_from("iIII", buf, start)
            if mask & 16384:
                raise RuntimeError("inotify event queue overflow")
            key = buf[start + 16:start + 16 + size].rstrip(b"\0")
            name = key.decode(errors="replace")
            if name.endswith(".rs") or name.endswith(".go"):
                opened.add(name)
            start += 16 + size
    return opened


def proc_rss_kib(pid: int) -> int | None:
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        return None
    return None


def group_alive(pgid: int) -> bool:
    try:
        os.killpg(pgid, 0)
    except (ProcessLookupError, PermissionError):
        return False
    return True


def kill_group(pid: int) -> None:
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(pid, sig)
        except (ProcessLookupError, PermissionError):
            return
        deadline = time.monotonic() + 1.0
        while time.monotonic() < deadline:
            if not group_alive(pid):
                return
            time.sleep(0.02)


def live_members(pid: int) -> int:
    """Count live processes in the group via /proc (best effort)."""
    count = 0
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            stat = (entry / "stat").read_text().split()
            if int(stat[4]) == pid and stat[2] not in ("Z", "X"):
                count += 1
        except (OSError, ValueError, IndexError):
            continue
    return count


def run_cli(binary: Path, args: list[str], cwd: Path, env: dict,
            timeout_s: float, inspect_stderr: bool = True) -> dict:
    """Run one timed CLI invocation in its own session; return measurements.

    ``rusage`` comes from ``os.wait4`` on the child itself (per-child peak),
    RSS is additionally sampled from ``/proc`` while it runs. On timeout or
    RSS/CPU abort the whole group is stopped and that fact is recorded.
    """
    out_fd, out_path = tempfile.mkstemp(prefix="fsq09-out-")
    err_fd, err_path = tempfile.mkstemp(prefix="fsq09-err-")
    measure_fd, measure_path = tempfile.mkstemp(prefix="fsq09-measure-")
    os.close(measure_fd)
    child_env = dict(env)
    child_env[MEASURE_LOG_ENV] = measure_path
    child_env[MEASURE_ALLOC_ENV] = "1"
    start = time.monotonic()
    first_any: float | None = None
    first_rebuilding: float | None = None
    sampled_peak_kib: int | None = None
    aborted: str | None = None
    stop_poll = threading.Event()

    child = sp.Popen(
        [str(binary), *args], cwd=cwd, env=child_env, stdin=sp.DEVNULL,
        stdout=out_fd, stderr=err_fd, start_new_session=True,
    )
    os.close(out_fd)
    os.close(err_fd)

    def poll() -> None:
        nonlocal first_any, first_rebuilding, sampled_peak_kib, aborted
        while not stop_poll.is_set():
            now = time.monotonic() - start
            try:
                if first_any is None and os.path.getsize(out_path) > 0:
                    first_any = now
                if inspect_stderr and first_rebuilding is None:
                    if REBUILDING.encode() in Path(err_path).read_bytes():
                        first_rebuilding = now
            except OSError:
                pass
            rss = proc_rss_kib(child.pid)
            if rss is not None:
                sampled_peak_kib = rss if sampled_peak_kib is None else max(
                    sampled_peak_kib, rss)
                if rss / 1024.0 > RSS_ABORT_MIB and aborted is None:
                    aborted = "ABORTED_RSS"
                    kill_group(child.pid)
            if now > timeout_s and aborted is None:
                aborted = "ABORTED_TIMEOUT"
                kill_group(child.pid)
            time.sleep(0.005)

    watcher = threading.Thread(target=poll, daemon=True)
    watcher.start()
    try:
        _, status, rusage = os.wait4(child.pid, 0)
    finally:
        stop_poll.set()
        watcher.join(timeout=2)
    wall = time.monotonic() - start
    child.returncode = os.waitstatus_to_exitcode(status)
    cpu_s = rusage.ru_utime + rusage.ru_stime
    if aborted is None and cpu_s > CPU_ABORT_S:
        aborted = "ABORTED_CPU"
    if first_any is None:
        first_any = wall
    grace_deadline = time.monotonic() + 2.0
    while group_alive(child.pid) and time.monotonic() < grace_deadline:
        time.sleep(0.02)
    members_after = live_members(child.pid)
    stdout = Path(out_path).read_text(errors="replace")
    stderr = Path(err_path).read_text(errors="replace")
    measure = summarize_measure_log(Path(measure_path))
    os.unlink(out_path)
    os.unlink(err_path)
    os.unlink(measure_path)
    return {
        "measure": measure,
        "wall_s": wall,
        "first_diagnostic_s": first_rebuilding if first_rebuilding is not None else first_any,
        "first_rebuilding_s": first_rebuilding,
        "cpu_s": cpu_s,
        "rss_peak_rusage_mib": rusage.ru_maxrss / 1024.0,
        "rss_peak_sampled_mib": (sampled_peak_kib / 1024.0
                                  if sampled_peak_kib is not None else None),
        "rc": child.returncode,
        "aborted": aborted,
        "live_after_stop": members_after,
        "stdout": stdout,
        "stderr": stderr,
    }


def base_env(home: Path) -> dict:
    env = {
        "HOME": str(home),
        "XDG_CACHE_HOME": str(home / "cache"),
        "PATH": os.defpath,
        "GIT_CONFIG_NOSYSTEM": "1",
    }
    return env


def git(env: dict, cwd: Path, *args: str) -> None:
    sp.run(["git", *args], cwd=cwd, env=env, check=True, timeout=30,
           stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL)


def build_topology(base: Path, copies: int, env: dict) -> dict:
    """Unmarked parent + main repo + ``copies`` marked checkouts under wt/.

    Copy 0 (when copies >= 1) is a real detached worktree whose Journey
    declaration sits on line 4; the main repository's sits on line 2, so a
    cross-checkout mix is observable. Remaining copies are marker-only
    directories carrying the same file, as in the incident topology.
    """
    parent = base / "workspace"
    main = parent / "main"
    main.mkdir(parents=True)
    git(env, main, "init", "-q")
    (main / "journey.go").write_text("package test\ntype Journey struct{}\n")
    git(env, main, "add", "journey.go")
    git(env, main, "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
        "commit", "-qm", "test: temporary fixture")
    active: Path | None = None
    wt_root = parent / "wt"
    wt_root.mkdir()
    if copies >= 1:
        active = wt_root / "active"
        git(env, main, "worktree", "add", "--quiet", "--detach", str(active))
        (active / "journey.go").write_text(
            "package test\n\n\ntype Journey struct{}\n")
    for i in range(max(0, copies - 1)):
        d = wt_root / f"copy{i:03d}"
        d.mkdir()
        (d / ".git").write_text("gitdir: ../fixture\n")
        (d / "journey.go").write_text("package test\ntype Journey struct{}\n")
    return {"parent": parent, "main": main, "active": active, "copies": copies}


def build_big_tree(base: Path, marked: bool, n_files: int = 20_005) -> Path:
    root = base / ("big-marked" if marked else "big-unmarked")
    root.mkdir(parents=True)
    if marked:
        (root / ".git").mkdir()
    per_dir = 200
    for i in range(n_files):
        d = root / f"pkg{i // per_dir:03d}"
        d.mkdir(exist_ok=True)
        if i == 0:
            (d / "journey.go").write_text("package test\n\ntype Journey struct{}\n")
        else:
            (d / f"file{i:05d}.go").write_text(
                f"package test\ntype Sym{i} struct{{}}\n")
    return root


def build_trace_workspace(base: Path) -> Path:
    ws = base / "trace-ws"
    ws.mkdir(parents=True)
    (ws / "a.rs").write_text("fn callee() -> u32 { 1 }\nfn caller() -> u32 { callee() }\n")
    return ws


def build_cancel_workspace(base: Path, n_files: int = 1000) -> Path:
    """Bounded multi-file Go workspace so a withdrawal lands on live work.

    The cancellation cell needs a producer with more than one batch in
    flight: 1,000 files span several 64-file batches, and the inotify
    IN_OPEN barrier fires on the first read; withdrawing then reaches the
    live producer before it can finish. The fixture stays small and
    disposable.
    """
    ws = base / "cancel-ws"
    ws.mkdir(parents=True)
    (ws / "a.go").write_text("package p\ntype Journey struct{}\n")
    for i in range(n_files):
        (ws / f"z{i:04d}.go").write_text(
            f"package p\nfunc f{i}_a() {{}}\nfunc f{i}_b() {{}}\n")
    return ws


def snapshot_files(cache_home: Path) -> list[dict]:
    snap_dir = cache_home / "cache" / "cognicode"
    if not snap_dir.is_dir():
        return []
    out = []
    for p in sorted(snap_dir.iterdir()):
        if p.is_file():
            st = p.stat()
            out.append({"name": p.name, "size": st.st_size,
                        "mtime_ns": st.st_mtime_ns})
    return out


def single_snapshot(cache_home: Path) -> Path:
    files = [cache_home / "cache" / "cognicode" / f["name"]
             for f in snapshot_files(cache_home)]
    if len(files) != 1:
        raise AssertionError(f"expected exactly one snapshot file, got {files}")
    return files[0]


def tamper_snapshot_version(snapshot: Path) -> bytes:
    """Rewrite the declared analyzer version digit-by-digit (CGH-284 method).

    Returns the pristine bytes so each repetition can restore the tampered
    state before its timed run.
    """
    version = BINARY_VERSION.encode()
    data = snapshot.read_bytes()
    hits = [i for i in range(len(data) - len(version) + 1)
            if data[i:i + len(version)] == version]
    if len(hits) != 1:
        raise AssertionError(
            f"snapshot declares version {BINARY_VERSION!r} {len(hits)} times, expected 1")
    other = bytes(ord("9") if chr(b).isdigit() else b for b in version)
    tampered = data[:hits[0]] + other + data[hits[0] + len(version):]
    snapshot.write_bytes(tampered)
    return data


class McpDaemon:
    """One cognicode-mcp stdio session; requests timed individually."""

    def __init__(self, binary: Path, cwd: Path, env: dict, stderr_path: Path,
                 measure_log: Path | None = None):
        self.stderr_path = stderr_path
        self.measure_log = measure_log or stderr_path.with_suffix(".measure.jsonl")
        child_env = dict(env)
        child_env[MEASURE_LOG_ENV] = str(self.measure_log)
        child_env[MEASURE_ALLOC_ENV] = "1"
        self._err_fd = open(stderr_path, "wb")
        start = time.monotonic()
        self.proc = sp.Popen(
            [str(binary), "--cwd", str(cwd)], stdin=sp.PIPE, stdout=sp.PIPE,
            stderr=self._err_fd, env=child_env, start_new_session=True, text=True,
            bufsize=1)
        self._next_id = 0
        self._responses: dict[int, dict] = {}
        self._first_byte_at: dict[int, float] = {}
        self._lock = threading.Lock()
        self._rss_series: list[tuple[float, int]] = []
        self._stop = threading.Event()
        self._reader = threading.Thread(target=self._read_loop, daemon=True)
        self._sampler = threading.Thread(target=self._sample_loop, daemon=True)
        self._reader.start()
        self._sampler.start()
        self._send({"jsonrpc": "2.0", "id": self._alloc_id(),
                    "method": "initialize",
                    "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                               "clientInfo": {"name": "fsq09-harness",
                                              "version": "0"}}})
        init = self._wait_id(1, TIMEOUT_MCP_S)
        self.init_s = time.monotonic() - start
        if init is None or "result" not in init:
            raise RuntimeError(f"MCP initialize failed: {init!r}")
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized",
                    "params": {}})

    def _alloc_id(self) -> int:
        self._next_id += 1
        return self._next_id

    def _send(self, obj: dict) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()

    def _read_loop(self) -> None:
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            now = time.monotonic()
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            rid = msg.get("id")
            if isinstance(rid, int):
                with self._lock:
                    self._first_byte_at.setdefault(rid, now)
                    self._responses[rid] = msg

    def _sample_loop(self) -> None:
        while not self._stop.is_set():
            rss = proc_rss_kib(self.proc.pid)
            if rss is not None:
                with self._lock:
                    self._rss_series.append((time.monotonic(), rss))
            time.sleep(0.01)

    def _wait_id(self, rid: int, timeout_s: float) -> dict | None:
        deadline = time.monotonic() + timeout_s
        while time.monotonic() < deadline:
            with self._lock:
                if rid in self._responses:
                    return self._responses[rid]
            if self.proc.poll() is not None:
                return None
            time.sleep(0.002)
        return None

    def is_alive(self) -> bool:
        return self.proc.poll() is None

    def measure_events(self) -> list[dict]:
        return read_measure_events(self.measure_log)

    def wait_measure(self, predicate, timeout_s: float) -> dict | None:
        deadline = time.monotonic() + max(0.0, timeout_s)
        while True:
            for event in self.measure_events():
                if predicate(event):
                    return event
            if time.monotonic() >= deadline:
                return None
            time.sleep(0.005)

    def call(self, tool: str, arguments: dict,
             timeout_s: float = TIMEOUT_MCP_S) -> dict:
        rid = self._alloc_id()
        start = time.monotonic()
        cpu_start = proc_cpu_s(self.proc.pid)
        self._send({"jsonrpc": "2.0", "id": rid, "method": "tools/call",
                    "params": {"name": tool, "arguments": arguments}})
        msg = self._wait_id(rid, timeout_s)
        end = time.monotonic()
        cpu_end = proc_cpu_s(self.proc.pid)
        with self._lock:
            first = self._first_byte_at.get(rid)
            window = [rss for at, rss in self._rss_series
                      if start <= at <= end]
        measure = measure_for_request(self.measure_events(), rid)
        return {
            "latency_s": end - start,
            "first_byte_s": (first - start) if first is not None else None,
            "response": msg,
            "request_id": rid,
            "timed_out": msg is None,
            "cpu_s": (cpu_end - cpu_start)
                     if cpu_start is not None and cpu_end is not None else None,
            "rss_peak_mib": (max(window) / 1024.0) if window else None,
            "measure": measure,
        }

    def rss_now_mib(self) -> float | None:
        rss = proc_rss_kib(self.proc.pid)
        return rss / 1024.0 if rss is not None else None

    def rss_peak_mib(self) -> float | None:
        with self._lock:
            if not self._rss_series:
                return None
            return max(v for _, v in self._rss_series) / 1024.0

    def cancel(self, request_id: int) -> None:
        self._send({"jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": {"requestId": request_id}})

    def fire_async(self, tool: str, arguments: dict) -> int:
        rid = self._alloc_id()
        self._send({"jsonrpc": "2.0", "id": rid, "method": "tools/call",
                    "params": {"name": tool, "arguments": arguments}})
        return rid

    def poll_id(self, rid: int, timeout_s: float) -> dict | None:
        return self._wait_id(rid, timeout_s)

    def close(self) -> dict:
        self._stop.set()
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=5)
        except sp.TimeoutExpired:
            kill_group(self.proc.pid)
            self.proc.wait(timeout=5)
        members = live_members(self.proc.pid)
        self._err_fd.close()
        return {"live_after_stop": members,
                "stderr_tail": self.stderr_path.read_text(
                    errors="replace")[-2000:] if self.stderr_path.exists() else ""}


def cli_result_payload(stdout: str) -> dict | None:
    try:
        parsed = json.loads(stdout)
    except (json.JSONDecodeError, TypeError):
        return None
    if isinstance(parsed, dict):
        result = parsed.get("result")
        if isinstance(result, dict):
            return result
    return None


def mcp_result_payload(response: dict | None) -> dict | None:
    """Extract the goal payload from an MCP tools/call response."""
    if not response or "result" not in response:
        return None
    result = response["result"]
    if isinstance(result, dict):
        structured = result.get("structuredContent")
        if isinstance(structured, dict) and isinstance(structured.get("result"), dict):
            return structured["result"]
        for item in result.get("content", []):
            if isinstance(item, dict) and item.get("type") == "text":
                try:
                    parsed = json.loads(item["text"])
                except (json.JSONDecodeError, TypeError):
                    continue
                if isinstance(parsed, dict):
                    return parsed.get("result", parsed)
    return None


def mcp_error_text(response: dict | None) -> str:
    if not response:
        return "<no response>"
    result = response.get("result")
    if isinstance(result, dict):
        texts = [c.get("text", "") for c in result.get("content", [])
                 if isinstance(c, dict)]
        prefix = "isError " if result.get("isError") else ""
        return prefix + " ".join(texts) + json.dumps(response.get("error", ""))
    return json.dumps(response.get("error", ""))


MEASURE_KEYS = ("wall_s", "first_diagnostic_s", "cpu_s",
                "rss_peak_rusage_mib", "rc", "aborted", "live_after_stop")


def clip(run: dict) -> dict:
    out = {k: run.get(k) for k in MEASURE_KEYS}
    out.update(measure_counters(run))
    return out


def mcp_run(r: dict, payload: dict | None = None, **extra) -> dict:
    """One MCP request observation with counters, CPU and sampled RSS."""
    measure = r.get("measure") or {}
    counters = measure.get("counters") or {}
    alloc_ok = bool(measure.get("alloc_instrumented"))
    entry = {
        "latency_s": r["latency_s"],
        "first_byte_s": r.get("first_byte_s"),
        "first_diagnostic_s": r.get("first_byte_s"),
        "cpu_s": r.get("cpu_s"),
        "rss_peak_mib": r.get("rss_peak_mib"),
        "graph_builds": counters.get("graph_builds"),
        "files_read": counters.get("files_read"),
        "pending_build": counters.get("pending_evaluated"),
        "alloc_count": counters.get("alloc_count") if alloc_ok else None,
        "alloc_bytes": counters.get("alloc_bytes") if alloc_ok else None,
        "alloc_instrumented": alloc_ok if measure else None,
    }
    attach_payload_pending(entry, payload)
    entry.update(extra)
    return entry


class Report:
    def __init__(self) -> None:
        self.checks: list[dict] = []
        self.cells: dict[str, dict] = {}
        self.not_run: list[dict] = []

    def check(self, cell: str, name: str, ok: bool, detail: str = "") -> None:
        self.checks.append({"cell": cell, "check": name,
                            "status": "PASS" if ok else "FAIL",
                            "detail": detail})

    def cell(self, name: str, data: dict) -> None:
        self.cells[name] = data

    def skip(self, cell: str, item: str, reason: str) -> None:
        self.not_run.append({"cell": cell, "item": item, "reason": reason})


def v2_problems(payload: dict | None, expect_line: int | None = None,
                min_files: int = 0) -> list[str]:
    """Contract problems of an ordinary-find (v2) payload; empty means clean."""
    if payload is None:
        return ["no payload"]
    problems = []
    if payload.get("schema_version") != "cognicode.goal.find/v2":
        problems.append(f"schema_version={payload.get('schema_version')!r}")
    if payload.get("graph_coverage_evaluated") is not False:
        problems.append("graph_coverage_evaluated is not false")
    if not isinstance(payload.get("declarations"), dict):
        problems.append("declarations absent")
    elif payload["declarations"].get("files_examined", 0) < min_files:
        problems.append(f"files_examined={payload['declarations'].get('files_examined')}")
    basis = payload.get("basis") or {}
    if basis.get("graph_source") is not None:
        problems.append(f"basis.graph_source={basis.get('graph_source')!r}")
    if expect_line is not None:
        locs = payload.get("locations") or []
        if len(locs) != 1:
            problems.append(f"locations={len(locs)}")
        elif locs[0].get("line") != expect_line:
            problems.append(f"line={locs[0].get('line')} expected {expect_line}")
    return problems


def comparable_payload(payload: dict | None) -> dict | None:
    """Answer payload with the provenance field normalised.

    A cold build answers with `graph_source: built` and a warm run with
    `graph_source: cache`; that difference is the point of the cache, not an
    answer difference. Everything else has to match.
    """
    if not isinstance(payload, dict):
        return None
    copy = json.loads(json.dumps(payload))
    for key in ("basis", "freshness"):
        section = copy.get(key)
        if isinstance(section, dict):
            section.pop("graph_source", None)
    return copy


def cli_parent_reject(binary: Path, topo: dict, home_root: Path,
                      reps: int, report: Report) -> None:
    cell = f"cli-parent-reject-copies{topo['copies']}"
    runs = []
    for i in range(reps):
        home = home_root / f"{cell}-{i}"
        home.mkdir(parents=True)
        r = run_cli(binary, ["find", "--symbol", "Journey", "--format", "json"],
                    topo["parent"], base_env(home), TIMEOUT_FIND_S)
        snaps = snapshot_files(home)
        rejected = (r["rc"] != 0
                    and "nested repository" in r["stdout"] + r["stderr"])
        clean = not snaps and r["aborted"] is None and r["live_after_stop"] == 0
        runs.append({**clip(r), "rejected": rejected,
                     "snapshots": len(snaps),
                     "stderr_tail": r["stderr"][-300:]})
        report.check(cell, f"rep{i} rejected without snapshot",
                     rejected and clean,
                     f"rc={r['rc']} snaps={len(snaps)} aborted={r['aborted']}")
    stats = cell_stats(runs, "wall_s")
    report.cell(cell, {"runs": runs, "wall": stats})
    report.check(cell, "p95 wall < 5s preflight budget",
                 stats["p95"] is not None and stats["p95"] < REJECT_P95_MAX_S,
                 f"p95={stats['p95']}")


def cli_chosen_find(binary: Path, topo: dict, home_root: Path,
                    reps: int, report: Report) -> None:
    for label, cwd, line in (("active", topo["active"], 4),
                             ("main", topo["main"], 2)):
        if cwd is None:
            continue
        cell = f"cli-find-{label}"
        runs = []
        for i in range(reps):
            home = home_root / f"{cell}-{i}"
            home.mkdir(parents=True)
            r = run_cli(binary, ["find", "--symbol", "Journey", "--format", "json"],
                        cwd, base_env(home), TIMEOUT_FIND_S)
            try:
                payload = json.loads(r["stdout"]).get("result")
            except (json.JSONDecodeError, AttributeError):
                payload = None
            problems = v2_problems(payload, expect_line=line, min_files=1)
            if payload is not None:
                loc_file = (payload.get("locations") or [{}])[0].get("file", "")
                if Path(loc_file).name != "journey.go":
                    problems.append(f"location file {loc_file!r}")
                if payload["declarations"]["files_examined"] != 1:
                    problems.append(
                        f"files_examined={payload['declarations']['files_examined']} expected 1")
            snaps = snapshot_files(home)
            if snaps:
                problems.append(f"snapshot created: {snaps}")
            if r["aborted"] is not None or r["live_after_stop"] != 0:
                problems.append(f"aborted={r['aborted']} live={r['live_after_stop']}")
            entry = {**clip(r), "problems": problems,
                     "files_examined": (payload or {}).get("declarations", {}).get("files_examined"),
                     "bytes_examined": (payload or {}).get("declarations", {}).get("bytes_examined")}
            attach_payload_pending(entry, payload)
            runs.append(entry)
            report.check(cell, f"rep{i} v2 single own declaration, no graph",
                         not problems and r["rc"] == 0, "; ".join(problems))
        report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                           "rss_rusage": cell_stats(runs, "rss_peak_rusage_mib"),
                           "cpu": cell_stats(runs, "cpu_s")})
        wall, rss = cell_stats(runs, "wall_s"), cell_stats(runs, "rss_peak_rusage_mib")
        report.check(cell, "wall p50<2s and p95<5s",
                     wall["p50"] is not None and wall["p50"] < FIND_P50_MAX_S
                     and wall["p95"] < FIND_P95_MAX_S,
                     f"p50={wall['p50']} p95={wall['p95']}")
        report.check(cell, "rss peak p95 < 512 MiB",
                     rss["p95"] is not None and rss["p95"] < RSS_P95_MAX_MIB,
                     f"p95={rss['p95']}")
        report.skip(cell, "pending evaluated",
                    "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")


def cli_no_result(binary: Path, topo: dict, home_root: Path,
                  reps: int, report: Report) -> None:
    cell = "cli-find-no-result"
    runs = []
    for i in range(reps):
        home = home_root / f"{cell}-{i}"
        home.mkdir(parents=True)
        r = run_cli(binary, ["find", "--symbol", "AbsentSymbolFsq09",
                             "--format", "json"],
                    topo["active"], base_env(home), TIMEOUT_FIND_S)
        try:
            payload = json.loads(r["stdout"]).get("result") or {}
        except (json.JSONDecodeError, AttributeError):
            payload = {}
        problems = v2_problems(payload)
        if payload.get("locations"):
            problems.append(f"fabricated locations: {payload['locations']}")
        status = ((payload.get("coverage") or {}).get("status") or "")
        if status != "complete":
            problems.append(f"coverage.status={status!r} (empty must not read as proven absence unless complete)")
        summary = payload.get("summary", "")
        if "not in the project's symbols" not in summary or "partial" in summary:
            problems.append(f"summary={summary!r}")
        entry = {**clip(r), "problems": problems}
        attach_payload_pending(entry, payload)
        runs.append(entry)
        report.check(cell, f"rep{i} honest absence (complete, no locations)",
                     not problems and r["rc"] == 0, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s")})
    report.skip(cell, "pending evaluated",
                "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")


def cli_trace(binary: Path, ws: Path, home_root: Path,
              reps: int, report: Report) -> None:
    args = ["trace", "--symbol", "caller", "--format", "json"]
    # Cold: fresh cache per repetition; first-ever build announces nothing.
    cell = "cli-trace-cold-nocache"
    runs, reference_stdout = [], None
    for i in range(reps):
        home = home_root / f"{cell}-{i}"
        home.mkdir(parents=True)
        r = run_cli(binary, args, ws, base_env(home), TIMEOUT_TRACE_COLD_S)
        snaps = snapshot_files(home)
        problems = []
        if r["rc"] != 0 or "caller" not in r["stdout"]:
            problems.append(f"rc={r['rc']} stdout has no caller")
        if REBUILDING in r["stderr"]:
            problems.append("first-ever build announced a rebuild")
        if len(snaps) != 1:
            problems.append(f"snapshots={len(snaps)} expected 1 (constructor ran)")
        if r["aborted"] is not None or r["live_after_stop"] != 0:
            problems.append(f"aborted={r['aborted']} live={r['live_after_stop']}")
        if reference_stdout is None:
            reference_stdout = r["stdout"]
        entry = {**clip(r), "problems": problems, "snapshots": len(snaps)}
        attach_payload_pending(entry, cli_result_payload(r["stdout"]))
        runs.append(entry)
        report.check(cell, f"rep{i} cold build answers and snapshots",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_rusage_mib")})
    stats = cell_stats(runs, "wall_s")
    report.check(cell, "p95 wall < 30s",
                 stats["p95"] is not None and stats["p95"] < TRACE_COLD_P95_MAX_S,
                 f"p95={stats['p95']}")

    # Warm + version-change share one sequentially built cache, like an upgrade.
    seq_home = home_root / "trace-seq"
    seq_home.mkdir(parents=True)
    setup = run_cli(binary, args, ws, base_env(seq_home), TIMEOUT_TRACE_COLD_S)
    if setup["rc"] != 0 or "caller" not in setup["stdout"]:
        report.check("cli-trace-warm-cache", "setup build", False,
                     f"rc={setup['rc']} stderr={setup['stderr'][-300:]!r}")
        return
    reference_stdout = setup["stdout"]
    snap_path = single_snapshot(seq_home)
    pristine = snap_path.read_bytes()
    scratch = home_root / "tamper-scratch"
    scratch.mkdir(parents=True)
    scratch_snap = scratch / "snapshot"
    scratch_snap.write_bytes(pristine)
    tamper_snapshot_version(scratch_snap)
    tampered = scratch_snap.read_bytes()
    other_version = "".join("9" if c.isdigit() else c for c in BINARY_VERSION)

    cell = "cli-trace-warm-cache"
    reference_payload = cli_result_payload(reference_stdout)
    runs = []
    for i in range(reps):
        before = snapshot_files(seq_home)
        r = run_cli(binary, args, ws, base_env(seq_home), TIMEOUT_TRACE_COLD_S)
        after = snapshot_files(seq_home)
        problems = []
        payload = cli_result_payload(r["stdout"])
        if r["rc"] != 0 or comparable_payload(payload) != comparable_payload(reference_payload):
            problems.append("warm answer differs from cold answer")
        if REBUILDING in r["stderr"]:
            problems.append("warm run announced a rebuild")
        if [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]:
            problems.append("snapshot rewritten on warm run (constructor ran)")
        entry = {**clip(r), "problems": problems}
        attach_payload_pending(entry, cli_result_payload(r["stdout"]))
        runs.append(entry)
        report.check(cell, f"rep{i} served without rebuild",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_rusage_mib")})
    stats = cell_stats(runs, "wall_s")
    report.check(cell, "p95 wall < 5s",
                 stats["p95"] is not None and stats["p95"] < TRACE_WARM_P95_MAX_S,
                 f"p95={stats['p95']}")

    cell = "cli-trace-version-change"
    runs = []
    for i in range(reps):
        snap_path.write_bytes(tampered)
        r = run_cli(binary, args, ws, base_env(seq_home), TIMEOUT_TRACE_COLD_S)
        problems = []
        payload = cli_result_payload(r["stdout"])
        if r["rc"] != 0 or comparable_payload(payload) != comparable_payload(reference_payload):
            problems.append("rebuilt answer differs from cold answer")
        if REBUILDING not in r["stderr"]:
            problems.append("rebuild not announced on stderr")
        if other_version not in r["stderr"]:
            problems.append(f"announcement does not name other analyzer {other_version}")
        if "is not served" not in r["stderr"]:
            problems.append("announcement does not say the snapshot is not served")
        if r["first_rebuilding_s"] is None:
            problems.append("no rebuild diagnostic timestamp")
        entry = {**clip(r), "problems": problems,
                 "stderr_tail": r["stderr"][-400:]}
        attach_payload_pending(entry, cli_result_payload(r["stdout"]))
        runs.append(entry)
        report.check(cell, f"rep{i} rebuild announced, same answer",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_rusage_mib")})
    # Leave the sequential cache rebuilt and warm for any later cell.
    snap_path.write_bytes(pristine)


def cli_find_v1(binary: Path, ws: Path, home_root: Path,
                reps: int, report: Report) -> None:
    """find with include_graph_coverage: true (v1), separated from v2/trace."""
    symbol = "caller"
    args = ["find", "--symbol", symbol, "--include-graph-coverage",
            "--format", "json"]

    cell = "cli-find-v1-cold-graph"
    runs = []
    for i in range(reps):
        home = home_root / f"{cell}-{i}"
        home.mkdir(parents=True)
        r = run_cli(binary, args, ws, base_env(home), TIMEOUT_TRACE_COLD_S)
        payload = cli_result_payload(r["stdout"])
        problems = []
        if r["rc"] != 0 or payload is None:
            problems.append(f"rc={r['rc']} payload={'present' if payload else 'absent'}")
        else:
            if payload.get("schema_version") != "cognicode.goal.find/v1":
                problems.append(f"schema_version={payload.get('schema_version')!r}")
            if payload.get("graph_coverage_evaluated") is not True:
                problems.append("graph_coverage_evaluated is not true")
            if symbol not in json.dumps(payload.get("locations", [])):
                problems.append("declaration missing")
        snaps = snapshot_files(home)
        if len(snaps) != 1:
            problems.append(f"snapshots={len(snaps)} expected 1 (graph built)")
        if r["aborted"] is not None or r["live_after_stop"] != 0:
            problems.append(f"aborted={r['aborted']} live={r['live_after_stop']}")
        entry = {**clip(r), "problems": problems, "snapshots": len(snaps)}
        attach_payload_pending(entry, payload)
        runs.append(entry)
        report.check(cell, f"rep{i} v1 find answers from built graph",
                     r["rc"] == 0 and not problems, "; ".join(problems))
        if r.get("measure"):
            counters = (r["measure"] or {}).get("counters") or {}
            report.check(cell, f"rep{i} constructor called once",
                         counters.get("graph_builds") == 1,
                         f"graph_builds={counters.get('graph_builds')}")
            report.check(cell, f"rep{i} files read counted",
                         (counters.get("files_read") or 0) >= 1,
                         f"files_read={counters.get('files_read')}")
        else:
            report.skip(cell, "measured counters", "binary has no measure instrumentation")
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                       "rss": cell_stats(runs, "rss_peak_rusage_mib"),
                       "cpu": cell_stats(runs, "cpu_s")})
    stats = cell_stats(runs, "wall_s")
    report.check(cell, "p95 wall < 30s",
                 stats["p95"] is not None and stats["p95"] < TRACE_COLD_P95_MAX_S,
                 f"p95={stats['p95']}")

    cell = "cli-find-v1-warm-graph"
    seq_home = home_root / "find-v1-warm"
    seq_home.mkdir(parents=True)
    setup = run_cli(binary, args, ws, base_env(seq_home), TIMEOUT_TRACE_COLD_S)
    reference = cli_result_payload(setup["stdout"])
    if setup["rc"] != 0 or reference is None:
        report.check(cell, "setup build", False,
                     f"rc={setup['rc']} stderr={setup['stderr'][-200:]!r}")
        return
    before = snapshot_files(seq_home)
    runs = []
    for i in range(reps):
        r = run_cli(binary, args, ws, base_env(seq_home), TIMEOUT_FIND_S)
        payload = cli_result_payload(r["stdout"])
        problems = []
        if r["rc"] != 0 or payload is None:
            problems.append(f"rc={r['rc']} payload={'present' if payload else 'absent'}")
        else:
            if payload.get("schema_version") != "cognicode.goal.find/v1":
                problems.append(f"schema_version={payload.get('schema_version')!r}")
            if payload.get("locations") != reference.get("locations"):
                problems.append("warm v1 answer differs from cold")
        after = snapshot_files(seq_home)
        if [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]:
            problems.append("snapshot rewritten on warm v1 run")
        if REBUILDING in r["stderr"]:
            problems.append("warm run announced a rebuild")
        if r["aborted"] is not None or r["live_after_stop"] != 0:
            problems.append(f"aborted={r['aborted']} live={r['live_after_stop']}")
        entry = {**clip(r), "problems": problems}
        attach_payload_pending(entry, payload)
        runs.append(entry)
        report.check(cell, f"rep{i} warm v1 served without rebuild",
                     r["rc"] == 0 and not problems, "; ".join(problems))
        if r.get("measure"):
            counters = (r["measure"] or {}).get("counters") or {}
            report.check(cell, f"rep{i} no constructor on warm v1",
                         counters.get("graph_builds") == 0,
                         f"graph_builds={counters.get('graph_builds')}")
            report.check(cell, f"rep{i} freshness read counted",
                         (counters.get("files_read") or 0) >= 1,
                         f"files_read={counters.get('files_read')}")
        else:
            report.skip(cell, "measured counters", "binary has no measure instrumentation")
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_rusage_mib")})
    stats = cell_stats(runs, "wall_s")
    report.check(cell, "p95 wall < 5s",
                 stats["p95"] is not None and stats["p95"] < TRACE_WARM_P95_MAX_S,
                 f"p95={stats['p95']}")


def cli_minimal_cells(binary: Path, ws: Path, home_root: Path,
                      reps: int, report: Report) -> None:
    """find v2 on the minimal tree plus a different (absent) query."""
    for cell, symbol in (("cli-find-v2-minimal", "caller"),
                         ("cli-find-v2-distinct-query", "AbsentSymbolFsq09")):
        runs = []
        for i in range(reps):
            home = home_root / f"{cell}-{i}"
            home.mkdir(parents=True)
            r = run_cli(binary, ["find", "--symbol", symbol, "--format", "json"],
                        ws, base_env(home), TIMEOUT_FIND_S)
            payload = cli_result_payload(r["stdout"])
            problems = v2_problems(
                payload,
                expect_line=2 if symbol == "caller" else None,
                min_files=1)
            if snapshot_files(home):
                problems.append("snapshot created by ordinary find")
            if r["rc"] != 0:
                problems.append(f"rc={r['rc']}")
            if r["aborted"] is not None or r["live_after_stop"] != 0:
                problems.append(f"aborted={r['aborted']} live={r['live_after_stop']}")
            entry = {**clip(r), "problems": problems}
            attach_payload_pending(entry, payload)
            runs.append(entry)
            report.check(cell, f"rep{i} v2 answer without graph",
                         not problems, "; ".join(problems))
            if r.get("measure"):
                counters = (r["measure"] or {}).get("counters") or {}
                report.check(cell, f"rep{i} no constructor on v2",
                             counters.get("graph_builds") == 0,
                             f"graph_builds={counters.get('graph_builds')}")
                report.check(cell, f"rep{i} v2 files read counted",
                             counters.get("files_read") is not None
                             and counters.get("files_read") >= 1,
                             f"files_read={counters.get('files_read')}")
            else:
                report.skip(cell, "measured counters",
                            "binary has no measure instrumentation")
        report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_rusage_mib")})
        report.skip(cell, "pending evaluated",
                    "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")


def cli_big(binary: Path, marked_root: Path, unmarked_root: Path,
            home_root: Path, reps: int, report: Report) -> None:
    cell = "cli-find-big-marked"
    runs = []
    for i in range(reps):
        home = home_root / f"{cell}-{i}"
        home.mkdir(parents=True)
        r = run_cli(binary, ["find", "--symbol", "Journey", "--format", "json"],
                    marked_root, base_env(home), TIMEOUT_BIG_S)
        try:
            payload = json.loads(r["stdout"]).get("result")
        except (json.JSONDecodeError, AttributeError):
            payload = None
        problems = v2_problems(payload, expect_line=3, min_files=ENTRY_LIMIT)
        if r["rc"] != 0:
            problems.append(f"rc={r['rc']}")
        if snapshot_files(home):
            problems.append("snapshot created by ordinary find")
        entry = {**clip(r), "problems": problems,
                 "files_examined": (payload or {}).get("declarations", {}).get("files_examined")}
        attach_payload_pending(entry, payload)
        runs.append(entry)
        report.check(cell, f"rep{i} legitimate >20000 tree searched from marked root",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
                       "rss": cell_stats(runs, "rss_peak_rusage_mib")})
    wall = cell_stats(runs, "wall_s")
    rss = cell_stats(runs, "rss_peak_rusage_mib")
    report.check(cell, "p95 wall < 90s", wall["p95"] is not None and wall["p95"] < BIG_P95_MAX_S,
                 f"p95={wall['p95']}")
    report.check(cell, "rss p95 < 2 GiB", rss["p95"] is not None and rss["p95"] < BIG_RSS_MAX_MIB,
                 f"p95={rss['p95']}")
    report.skip(cell, "pending evaluated",
                "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")

    cell = "cli-find-big-unmarked-reject"
    runs = []
    for i in range(reps):
        home = home_root / f"{cell}-{i}"
        home.mkdir(parents=True)
        r = run_cli(binary, ["find", "--symbol", "Journey", "--format", "json"],
                    unmarked_root, base_env(home), TIMEOUT_FIND_S)
        refused = (r["rc"] != 0
                   and f"exceeds {ENTRY_LIMIT} entries" in r["stdout"] + r["stderr"])
        clean = not snapshot_files(home) and r["aborted"] is None
        runs.append({**clip(r), "refused": refused})
        report.check(cell, f"rep{i} unmarked >20000 refused by entry limit",
                     refused and clean, f"rc={r['rc']} aborted={r['aborted']}")
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s")})
    stats = cell_stats(runs, "wall_s")
    report.check(cell, "p95 wall < 5s", stats["p95"] is not None and stats["p95"] < REJECT_P95_MAX_S,
                 f"p95={stats['p95']}")


def mcp_daemon(binary: Path, cwd: Path, home: Path, err_path: Path,
               measure_log: Path | None = None) -> McpDaemon:
    home.mkdir(parents=True, exist_ok=True)
    return McpDaemon(binary, cwd, base_env(home), err_path,
                     measure_log or err_path.with_suffix(".measure.jsonl"))


def mcp_find_v1(binary: Path, ws: Path, work: Path,
                reps: int, report: Report) -> None:
    """MCP find with include_graph_coverage: true (v1), separated from v2."""
    cell = "mcp-find-v1-cold-graph"
    runs = []
    for i in range(reps):
        home = work / f"home-mcp-v1-cold-{i}"
        daemon = mcp_daemon(binary, ws, home, work / f"mcp-v1-cold-{i}.err")
        close: dict = {}
        try:
            r = daemon.call("find", {"symbol": "caller",
                                     "include_graph_coverage": True},
                            TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            problems = []
            if r["timed_out"] or payload is None:
                problems.append("timed out" if r["timed_out"] else "no payload")
            else:
                if payload.get("schema_version") != "cognicode.goal.find/v1":
                    problems.append(f"schema_version={payload.get('schema_version')!r}")
                if payload.get("graph_coverage_evaluated") is not True:
                    problems.append("graph_coverage_evaluated is not true")
                if "caller" not in json.dumps(payload.get("locations", [])):
                    problems.append("declaration missing")
            snaps = snapshot_files(home)
            if len(snaps) != 1:
                problems.append(f"snapshots={len(snaps)} expected 1")
            runs.append(mcp_run(r, payload, problems=problems,
                                snapshots=len(snaps)))
            report.check(cell, f"rep{i} v1 find answers from built graph",
                         not problems, "; ".join(problems))
        finally:
            close = daemon.close()
        report.check(cell, f"rep{i} zero live own jobs after stop",
                     close.get("live_after_stop") == 0,
                     f"{close.get('live_after_stop')}")
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_mib")})

    cell = "mcp-find-v1-warm-graph"
    home = work / "home-mcp-v1-warm"
    daemon = mcp_daemon(binary, ws, home, work / "mcp-v1-warm.err")
    runs = []
    close = {}
    try:
        prime = daemon.call("find", {"symbol": "caller",
                                     "include_graph_coverage": True},
                            TIMEOUT_TRACE_COLD_S)
        prime_payload = mcp_result_payload(prime["response"])
        before = snapshot_files(home)
        for i in range(reps):
            r = daemon.call("find", {"symbol": "caller",
                                     "include_graph_coverage": True},
                            TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            problems = []
            if r["timed_out"] or payload is None:
                problems.append("timed out" if r["timed_out"] else "no payload")
            elif payload.get("schema_version") != "cognicode.goal.find/v1":
                problems.append(f"schema_version={payload.get('schema_version')!r}")
            runs.append(mcp_run(r, payload, problems=problems))
            report.check(cell, f"rep{i} warm v1 answer", not problems,
                         "; ".join(problems))
        after = snapshot_files(home)
        rewritten = [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]
        report.check(cell, "setup call built the graph (snapshot exists)",
                     prime_payload is not None and len(before) == 1,
                     f"before={len(before)}")
        report.check(cell, "warm v1 calls do not rewrite the snapshot",
                     not rewritten, "rewritten" if rewritten else "")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib")})
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close.get("live_after_stop") == 0, f"{close.get('live_after_stop')}")


def mcp_minimal_cells(binary: Path, ws: Path, work: Path,
                      reps: int, report: Report) -> None:
    """Quick suite MCP cells: v2 find and cold/warm trace on a minimal tree."""
    cell = "mcp-find-v2-minimal"
    home = work / "home-mcp-v2-minimal"
    daemon = mcp_daemon(binary, ws, home, work / "mcp-v2-minimal.err")
    runs = []
    close = {}
    try:
        for i in range(reps):
            r = daemon.call("find", {"symbol": "caller"}, TIMEOUT_FIND_S)
            payload = mcp_result_payload(r["response"])
            problems = v2_problems(payload, expect_line=2, min_files=1)
            if r["timed_out"]:
                problems.append("timed out")
            runs.append(mcp_run(r, payload, problems=problems))
            report.check(cell, f"rep{i} v2 answer without graph",
                         not problems, "; ".join(problems))
        report.check(cell, "no snapshot created by ordinary find",
                     not snapshot_files(home), "")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib")})
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close.get("live_after_stop") == 0, f"{close.get('live_after_stop')}")
    report.skip(cell, "pending evaluated",
                "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")

    cell = "mcp-trace-cold-minimal"
    runs = []
    for i in range(reps):
        home = work / f"home-mcp-trace-cold-{i}"
        daemon = mcp_daemon(binary, ws, home, work / f"mcp-trace-cold-{i}.err")
        close = {}
        try:
            r = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            snaps = snapshot_files(home)
            ok = (payload is not None and "caller" in json.dumps(payload)
                  and len(snaps) == 1 and not r["timed_out"])
            runs.append(mcp_run(r, payload, ok=ok, snapshots=len(snaps)))
            report.check(cell, f"rep{i} cold trace answers and snapshots",
                         ok, f"payload={'caller' in json.dumps(payload or {})}")
        finally:
            close = daemon.close()
        report.check(cell, f"rep{i} zero live own jobs after stop",
                     close.get("live_after_stop") == 0,
                     f"{close.get('live_after_stop')}")
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_mib")})

    cell = "mcp-trace-warm-minimal"
    home = work / "home-mcp-trace-warm"
    daemon = mcp_daemon(binary, ws, home, work / "mcp-trace-warm.err")
    runs = []
    close = {}
    try:
        prime = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
        prime_ok = mcp_result_payload(prime["response"]) is not None
        before = snapshot_files(home)
        for i in range(reps):
            r = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            ok = payload is not None and "caller" in json.dumps(payload)
            runs.append(mcp_run(r, payload, ok=ok))
            report.check(cell, f"rep{i} warm trace answers", ok, "")
        after = snapshot_files(home)
        rewritten = [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]
        report.check(cell, "setup call built the graph (snapshot exists)",
                     prime_ok and len(before) == 1, f"before={len(before)}")
        report.check(cell, "warm calls do not rewrite the snapshot", not rewritten, "")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib")})
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close.get("live_after_stop") == 0, f"{close.get('live_after_stop')}")


def mcp_cells(binary: Path, topo81: dict, trace_ws: Path, big_marked: Path,
              work: Path, reps: int, report: Report) -> None:
    # Ordinary find from the chosen worktree (one daemon, in-session reps).
    cell = "mcp-find-active"
    home = work / "home-mcp-active"
    daemon = mcp_daemon(binary, topo81["active"], home, work / "mcp-active.err")
    runs = []
    try:
        for i in range(reps):
            r = daemon.call("find", {"symbol": "Journey"})
            payload = mcp_result_payload(r["response"])
            problems = v2_problems(payload, expect_line=4, min_files=1)
            if payload is not None and payload["declarations"]["files_examined"] != 1:
                problems.append("files_examined != 1")
            if r["timed_out"]:
                problems.append("timed out")
            runs.append(mcp_run(r, payload, problems=problems))
            report.check(cell, f"rep{i} v2 single own declaration",
                         not problems, "; ".join(problems))
        snaps = snapshot_files(home)
        report.check(cell, "no snapshot created by ordinary find",
                     not snaps, f"{snaps}")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib"),
                           "init_s": daemon.init_s,
                           "daemon_rss_peak_mib": daemon.rss_peak_mib()})
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close["live_after_stop"] == 0, f"{close['live_after_stop']}")
    report.skip(cell, "pending evaluated",
                "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")

    # Absent symbol in the same session shape (fresh daemon on active).
    cell = "mcp-find-no-result"
    home = work / "home-mcp-noresult"
    daemon = mcp_daemon(binary, topo81["active"], home, work / "mcp-noresult.err")
    runs = []
    try:
        for i in range(reps):
            r = daemon.call("find", {"symbol": "AbsentSymbolFsq09"})
            payload = mcp_result_payload(r["response"]) or {}
            problems = v2_problems(payload)
            if payload.get("locations"):
                problems.append("fabricated locations")
            if ((payload.get("coverage") or {}).get("status") or "") != "complete":
                problems.append("coverage not complete")
            if "not in the project's symbols" not in payload.get("summary", ""):
                problems.append(f"summary={payload.get('summary')!r}")
            runs.append(mcp_run(r, payload, problems=problems))
            report.check(cell, f"rep{i} honest absence", not problems,
                         "; ".join(problems))
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib")})
    finally:
        daemon.close()
    report.skip(cell, "pending evaluated",
                "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")

    # Parent rejection over MCP: fresh daemon per rep on the unmarked parent.
    cell = "mcp-find-parent-reject"
    runs = []
    for i in range(reps):
        home = work / f"home-mcp-reject-{i}"
        daemon = mcp_daemon(binary, topo81["parent"], home, work / f"mcp-reject-{i}.err")
        try:
            r = daemon.call("find", {"symbol": "Journey"})
            text = mcp_error_text(r["response"])
            rejected = "nested repository" in text
            clean = not snapshot_files(home)
            runs.append(mcp_run(r, None, rejected=rejected,
                                error_tail=text[-300:]))
            report.check(cell, f"rep{i} parent rejected without snapshot",
                         rejected and clean, text[-300:])
        finally:
            daemon.close()
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_mib")})
    stats = cell_stats(runs, "latency_s")
    report.check(cell, "p95 latency < 5s",
                 stats["p95"] is not None and stats["p95"] < REJECT_P95_MAX_S,
                 f"p95={stats['p95']}")
    report.skip(cell, "pending evaluated",
                "request rejected before any graph or declaration contract ran")

    # Graph-cache scenarios over MCP trace.
    cell = "mcp-trace-cold-nocache"
    runs = []
    for i in range(reps):
        home = work / f"home-mcp-cold-{i}"
        daemon = mcp_daemon(binary, trace_ws, home, work / f"mcp-cold-{i}.err")
        try:
            r = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            ok = (payload is not None and "caller" in json.dumps(payload)
                  and len(snapshot_files(home)) == 1 and not r["timed_out"])
            runs.append(mcp_run(r, payload, ok=ok,
                                snapshots=len(snapshot_files(home))))
            report.check(cell, f"rep{i} cold trace answers and snapshots", ok,
                         f"payload={'caller' in json.dumps(payload or {})}")
        finally:
            daemon.close()
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_mib")})

    cell = "mcp-trace-warm-cache"
    home = work / "home-mcp-warm"
    daemon = mcp_daemon(binary, trace_ws, home, work / "mcp-warm.err")
    runs = []
    try:
        prime = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
        prime_ok = mcp_result_payload(prime["response"]) is not None
        before = snapshot_files(home)
        for i in range(reps):
            r = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            ok = payload is not None and "caller" in json.dumps(payload)
            runs.append(mcp_run(r, payload, ok=ok))
            report.check(cell, f"rep{i} warm trace answers", ok, "")
        after = snapshot_files(home)
        rewritten = [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]
        report.check(cell, "setup call built the graph (snapshot exists)",
                     prime_ok and len(before) == 1, f"before={before}")
        report.check(cell, "warm calls do not rewrite the snapshot", not rewritten,
                     f"before={before} after={after}")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib")})
        warm_snapshot = single_snapshot(home)
        warm_bytes = warm_snapshot.read_bytes()
        warm_name = warm_snapshot.name
    finally:
        daemon.close()

    cell = "mcp-trace-version-change"
    runs = []
    for i in range(reps):
        home = work / f"home-mcp-version-{i}"
        snap_dir = home / "cache" / "cognicode"
        snap_dir.mkdir(parents=True)
        seeded = snap_dir / warm_name
        seeded.write_bytes(warm_bytes)
        tamper_snapshot_version(seeded)
        tampered_bytes = seeded.read_bytes()
        daemon = mcp_daemon(binary, trace_ws, home, work / f"mcp-version-{i}.err")
        close_info: dict = {}
        try:
            r = daemon.call("trace", {"symbol": "caller"}, TIMEOUT_TRACE_COLD_S)
            payload = mcp_result_payload(r["response"])
            answered = payload is not None and "caller" in json.dumps(payload)
            after_bytes = seeded.read_bytes()
            # A deterministic rebuild may reproduce the pristine bytes
            # exactly, so byte-equality with the warm snapshot proves
            # nothing either way. The discriminators are: the tampered
            # bytes are gone, and this analyzer's version is declared.
            rewritten = (after_bytes != tampered_bytes
                         and BINARY_VERSION.encode() in after_bytes)
            runs.append(mcp_run(r, payload, answered=answered,
                                snapshot_rewritten=rewritten))
            report.check(cell, f"rep{i} tampered snapshot not served; answer correct",
                         answered and rewritten,
                         f"answered={answered} rewritten={rewritten}")
        finally:
            close_info = daemon.close()
        tail = close_info.get("stderr_tail", "")
        if len(runs) > i:
            runs[-1]["rebuild_warned"] = "another analyzer" in tail
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                       "cpu": cell_stats(runs, "cpu_s"),
                       "rss": cell_stats(runs, "rss_peak_mib")})

    # Legitimate big tree over MCP (marked root, in-session reps).
    cell = "mcp-find-big-marked"
    home = work / "home-mcp-big"
    daemon = mcp_daemon(binary, big_marked, home, work / "mcp-big.err")
    runs = []
    try:
        for i in range(reps):
            r = daemon.call("find", {"symbol": "Journey"}, TIMEOUT_BIG_S)
            payload = mcp_result_payload(r["response"])
            problems = v2_problems(payload, expect_line=3, min_files=ENTRY_LIMIT)
            if r["timed_out"]:
                problems.append("timed out")
            runs.append(mcp_run(r, payload, problems=problems,
                                files_examined=(payload or {}).get("declarations", {}).get("files_examined")))
            report.check(cell, f"rep{i} big marked tree searched", not problems,
                         "; ".join(problems))
        peak = daemon.rss_peak_mib()
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "cpu": cell_stats(runs, "cpu_s"),
                           "rss": cell_stats(runs, "rss_peak_mib"),
                           "daemon_rss_peak_mib": peak})
        report.check(cell, "daemon rss peak < 2 GiB",
                     peak is not None and peak < BIG_RSS_MAX_MIB, f"peak={peak} MiB")
    finally:
        daemon.close()
    report.skip(cell, "pending evaluated",
                "v2 declaration contract: graph_coverage_evaluated=false, not inferred as zero")


def observe_withdrawal(daemon, tool: str, arguments: dict,
                       watch_dir: Path | None = None,
                       start_deadline_s: float = START_DEADLINE_S,
                       read_deadline_s: float = KILL_ACTIVE_DEADLINE_S,
                       end_deadline_s: float = CANCEL_END_DEADLINE_S) -> dict:
    """Fire one request, wait for its start barrier, withdraw it, await its end.

    Every wait is an observed event with a hard deadline (request_start,
    inotify IN_OPEN, request_end): no sleep decides whether a producer stopped.
    A request still active past the end deadline is returned as active so the
    cell can fail it instead of hiding it behind close().
    """
    watch_fd, libc, watch_error = (None, None, None)
    if watch_dir is not None:
        watch_fd, libc, watch_error = inotify_open_watch(watch_dir)
    opened: set[str] = set()
    stray_reads: set[str] = set()
    rid = daemon.fire_async(tool, arguments)
    try:
        started = await_lifecycle(
            daemon, rid, start_deadline_s,
            until=lambda obs: obs["started"]
            or obs["classification"] in ("dead_before_start", "finished",
                                         "finished_late_withdrawal",
                                         "completed_despite_cancel",
                                         "cancelled", "unfinished"))
        read_barrier = False
        if started["started"] and watch_fd is not None:
            barrier_deadline = time.monotonic() + max(0.0, read_deadline_s)
            while time.monotonic() < barrier_deadline:
                try:
                    opened |= drain_inotify(watch_fd, libc)
                except (RuntimeError, OSError) as exc:
                    watch_error = str(exc)
                    break
                live = request_lifecycle(daemon.measure_events(), rid,
                                         daemon.is_alive())
                if opened or live["ended"] or not daemon.is_alive():
                    break
                time.sleep(0.002)
            read_barrier = bool(opened)
        # Lifecycle immediately before the withdrawal is sent: an ended
        # request means the work beat the withdrawal (never a cancelled
        # cell pass), whatever the later cancel notification records.
        pre_cancel = request_lifecycle(daemon.measure_events(), rid,
                                       daemon.is_alive())
        ended_before_withdraw = bool(pre_cancel["ended"]) or (
            pre_cancel["classification"] in ("dead_before_start",
                                             "ended_without_record"))
        cancel_sent = False
        if daemon.is_alive():
            try:
                daemon.cancel(rid)
                cancel_sent = True
            except (BrokenPipeError, OSError):
                pass
        if not cancel_sent:
            ended_before_withdraw = True
        final = await_lifecycle(
            daemon, rid, end_deadline_s,
            until=lambda obs: obs["ended"]
            or obs["classification"] in ("dead_before_start", "ended_without_record"))
        # Observation window (not a barrier): no new source read may follow
        # the end event; a stray open means the producer outlived its answer.
        if watch_fd is not None and final["ended"]:
            try:
                opened |= drain_inotify(watch_fd, libc)
            except (RuntimeError, OSError) as exc:
                watch_error = str(exc)
            quiet_deadline = time.monotonic() + READ_QUIET_S
            while time.monotonic() < quiet_deadline:
                try:
                    stray_reads |= drain_inotify(watch_fd, libc)
                except (RuntimeError, OSError) as exc:
                    watch_error = str(exc)
                    break
                time.sleep(0.01)
        response = daemon.poll_id(rid, 2.0) if final["ended"] else None
    finally:
        if watch_fd is not None:
            try:
                os.close(watch_fd)
            except OSError:
                pass
    return {
        "request_id": rid,
        "start": started,
        "read_barrier": read_barrier,
        "opened_files": sorted(opened),
        "stray_reads": sorted(stray_reads),
        "watch_error": watch_error,
        "cancel_sent": cancel_sent,
        "ended_before_withdraw": ended_before_withdraw,
        "pre_cancel_classification": pre_cancel["classification"],
        "cancel_recorded": bool(final["cancel_events"]),
        "cancel_matched": bool(final["matched_cancel"]),
        "final": final,
        "response": response,
    }


def response_outcome(response: dict | None) -> str:
    if response is None:
        return "no-response"
    if "error" in response:
        return "error-response"
    result = response.get("result") or {}
    return "isError" if result.get("isError") else "completed"


def cancel_cell(binary: Path, ws: Path, work: Path, report: Report,
                quick: bool = False, watch_dir: Path | None = None) -> None:
    """Withdraw an MCP request, observe its lifecycle, then recover (AC1/AC4)."""
    cell = "mcp-cancel-minimal" if quick else "mcp-cancel-recovery"
    foreign_cell = f"{cell}-foreign"
    home = work / f"home-{cell}"
    daemon = mcp_daemon(binary, ws, home, work / f"{cell}.err")
    try:
        baseline = daemon.rss_now_mib()
        obs = observe_withdrawal(
            daemon, "trace", {"symbol": "Journey"},
            watch_dir=watch_dir if watch_dir is not None else None)
        final = obs["final"]
        classification = final["classification"]
        outcome = response_outcome(obs["response"])
        for check in withdrawal_cell_checks(obs):
            report.check(cell, check["name"], check["ok"], check["detail"])
        if watch_dir is not None or quick:
            report.check(cell, "no stray source read after end event",
                         not obs["stray_reads"],
                         f"stray={obs['stray_reads']} watch_error={obs['watch_error']}")
        if quick:
            small_args = ("inspect", {"file": "a.go"})
        else:
            small_args = ("inspect", {"file": "pkg000/journey.go"})
        marker = "Journey"
        insp = daemon.call(small_args[0], small_args[1], 30.0)
        payload = mcp_result_payload(insp["response"])
        semantics_ok = payload is not None and marker in json.dumps(payload)
        latency_ok = insp["latency_s"] < 5.0 and not insp["timed_out"]
        settled, settle_wait_s, settle_stable = settle_rss(daemon)
        peak = daemon.rss_peak_mib()
        retained = (settled - baseline
                    if settled is not None and baseline is not None else None)
        temporary = (peak - baseline
                     if peak is not None and baseline is not None else None)
        report.cell(cell, {
            "classification": classification,
            "outcome": final.get("outcome"),
            "response_outcome": outcome,
            "cancel_matched": obs["cancel_matched"],
            "cancel_recorded": obs["cancel_recorded"],
            "ended_before_withdraw": obs["ended_before_withdraw"],
            "pre_cancel_classification": obs["pre_cancel_classification"],
            "withdrawal_before_end": final.get("withdrawal_before_end"),
            "late_matched_cancel": final.get("late_matched_cancel"),
            "timed_out": bool(final.get("timed_out")),
            "start_classification": obs["start"]["classification"],
            "read_barrier": obs["read_barrier"],
            "opened_files": obs["opened_files"],
            "stray_reads": obs["stray_reads"],
            "elapsed_s": final.get("elapsed_s"),
            "counters": final.get("counters"),
            "alloc_instrumented": final.get("alloc_instrumented"),
            "baseline_rss_mib": baseline,
            "peak_rss_mib": peak,
            "settled_rss_mib": settled,
            "settle_wait_s": settle_wait_s,
            "settle_stable": settle_stable,
            "retained_above_baseline_mib": retained,
            "temporary_peak_above_baseline_mib": temporary,
            "inspect_latency_s": insp["latency_s"],
            "inspect_semantics_ok": semantics_ok,
            "fixture_files": (len(list(ws.glob("*.go"))) if quick else None),
        })
        report.check(cell, "small query correct and fast after cancel",
                     semantics_ok and latency_ok,
                     f"latency={insp['latency_s']:.3f}s outcome={outcome} "
                     f"classification={classification}")
        report.check(cell, "retained rss <= baseline + 1 GiB after settle",
                     retained is not None and retained <= RETAINED_MAX_MIB,
                     f"retained={retained} temporary_peak={temporary}")

        # Foreign / late cancellation: an unknown id or an already ended
        # request must be recorded unmatched and must not poison what follows.
        done = daemon.call(small_args[0], small_args[1], 30.0)
        ended_id = done["request_id"]
        unknown_id = 9_999_999
        daemon.cancel(unknown_id)
        unknown = daemon.wait_measure(
            lambda e: e.get("event") == "request_cancel"
            and e.get("id") == unknown_id, 3.0)
        report.check(foreign_cell, "cancel for unknown request is unmatched",
                     unknown is not None and unknown.get("matched") is False,
                     f"event={unknown}")
        daemon.cancel(ended_id)
        late = daemon.wait_measure(
            lambda e: e.get("event") == "request_cancel"
            and e.get("id") == ended_id, 3.0)
        report.check(foreign_cell, "late cancel for ended request is unmatched",
                     late is not None and late.get("matched") is False,
                     f"event={late}")
        after = daemon.call(small_args[0], small_args[1], 30.0)
        after_obs = request_lifecycle(daemon.measure_events(),
                                      after["request_id"], daemon.is_alive())
        after_payload = mcp_result_payload(after["response"])
        after_ok = (after_payload is not None
                    and marker in json.dumps(after_payload)
                    and not after["timed_out"]
                    and after_obs["outcome"] == "ok"
                    and not after_obs["cancelled_flag"]
                    and not after_obs["matched_cancel"])
        report.check(foreign_cell,
                     "foreign cancellation does not affect the next request",
                     after_ok,
                     f"outcome={after_obs.get('outcome')} "
                     f"cancelled_flag={after_obs.get('cancelled_flag')} "
                     f"matched_cancel={after_obs.get('matched_cancel')}")
        report.cell(foreign_cell, {
            "unknown_cancel": unknown,
            "late_cancel": late,
            "next_request_outcome": after_obs.get("outcome"),
            "next_request_ok": after_ok,
        })
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close["live_after_stop"] == 0, f"{close['live_after_stop']}")
    report.check(foreign_cell, "zero live own jobs after daemon stop",
                 close["live_after_stop"] == 0, f"{close['live_after_stop']}")


def cli_kill_cell(binary: Path, ws: Path, work: Path, report: Report,
                  quick: bool = False, symbol: str = "Journey",
                  small_args: list[str] | None = None,
                  small_marker: str = "Journey") -> None:
    """SIGTERM a CLI producer after its start barrier; group and next query."""
    cell = "cli-kill-minimal" if quick else "cli-kill-recovery"
    home = work / f"home-{cell}"
    home.mkdir(parents=True, exist_ok=True)
    env = base_env(home)
    out_fd, out_path = tempfile.mkstemp(prefix="fsq09-kill-out-")
    err_fd, err_path = tempfile.mkstemp(prefix="fsq09-kill-err-")
    m_fd, measure_path = tempfile.mkstemp(prefix="fsq09-kill-measure-")
    os.close(m_fd)
    child_env = dict(env)
    child_env[MEASURE_LOG_ENV] = measure_path
    child_env[MEASURE_ALLOC_ENV] = "1"
    child = sp.Popen([str(binary), "trace", "--symbol", symbol],
                     cwd=ws, env=child_env, stdin=sp.DEVNULL,
                     stdout=out_fd, stderr=err_fd, start_new_session=True)
    os.close(out_fd)
    os.close(err_fd)
    # Barrier: the process must have entered the goal before the stop.
    start_deadline = time.monotonic() + KILL_ACTIVE_DEADLINE_S
    start_event = None
    while time.monotonic() < start_deadline:
        events = read_measure_events(Path(measure_path))
        start_event = next((e for e in events
                            if e.get("event") == "request_start"), None)
        if start_event is not None or child.poll() is not None:
            break
        time.sleep(0.005)
    was_running = child.poll() is None
    if was_running:
        kill_group(child.pid)
    try:
        _, status, _rusage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
    except ChildProcessError:
        child.wait()
    deadline = time.monotonic() + 2.0
    while group_alive(child.pid) and time.monotonic() < deadline:
        time.sleep(0.02)
    members = live_members(child.pid)
    events = read_measure_events(Path(measure_path))
    lifecycle = request_lifecycle(events, None, process_alive=False)
    os.unlink(out_path)
    os.unlink(err_path)
    os.unlink(measure_path)
    small_home = work / f"home-{cell}-small"
    small_home.mkdir(parents=True, exist_ok=True)
    small = run_cli(binary,
                    small_args or ["inspect", "--file", "pkg000/journey.go",
                                   "--format", "json"],
                    ws, base_env(small_home), TIMEOUT_FIND_S)
    small_ok = small["rc"] == 0 and small_marker in small["stdout"]
    report.cell(cell, {
        "started_observed": start_event is not None,
        "build_was_running_at_kill": was_running,
        "killed_rc": child.returncode,
        "lifecycle": lifecycle["classification"],
        "outcome": lifecycle.get("outcome"),
        "ended": lifecycle["ended"],
        "live_after_stop": members,
        "small_query_wall_s": small["wall_s"],
        "small_query_ok": small_ok,
        "measure_counters": lifecycle.get("counters"),
    })
    report.check(cell, "request start observed before stop",
                 start_event is not None
                 and lifecycle["classification"] != "dead_before_start",
                 f"start={start_event is not None} "
                 f"classification={lifecycle['classification']}")
    report.check(cell, "process did not die before starting",
                 lifecycle["classification"] != "dead_before_start",
                 f"classification={lifecycle['classification']}")
    report.check(cell, "own group empty within 2s of stop",
                 members == 0, f"members={members} was_running={was_running}")
    report.check(cell, "small query correct and <5s after kill",
                 small_ok and small["wall_s"] < 5.0,
                 f"wall={small['wall_s']:.3f}s rc={small['rc']}")


def fmt(v: float | None, digits: int = 3) -> str:
    return "-" if v is None else f"{v:.{digits}f}"


def counter_summary(data: dict) -> dict:
    runs = data.get("runs") or []
    def total(key):
        vals = [r.get(key) for r in runs if isinstance(r.get(key), (int, float))]
        return int(sum(vals)) if vals else None
    pending_vals = [r.get("pending_evaluated") for r in runs
                    if isinstance(r.get("pending_evaluated"), int)]
    pending_reasons = sorted({r.get("pending_not_evaluated_reason")
                              for r in runs
                              if r.get("pending_evaluated") is None
                              and r.get("pending_not_evaluated_reason")})
    return {
        "runs": len(runs),
        "graph_builds": total("graph_builds"),
        "files_read": total("files_read"),
        "pending_evaluated": sum(pending_vals) if pending_vals else None,
        "pending_reason": "; ".join(pending_reasons) if pending_reasons else None,
        "alloc_count": total("alloc_count"),
        "alloc_bytes": total("alloc_bytes"),
    }


def fmt_int(v) -> str:
    return "-" if v is None else f"{int(v)}"


def render_markdown(report: Report, env_block: dict) -> str:
    env = env_block.get("environment") or {}
    duration = env_block.get("duration_s")
    lines = [
        "# FSQ-09 measurement run",
        "",
        f"- mode: `{env_block.get('mode', 'full')}` "
        f"(repetitions per timed cell: {env_block['reps']})",
        f"- binaries: `{env_block['cognicode']}` / `{env_block['mcp']}` "
        f"(version {env_block['version']})",
        f"- binaries sha256: `{env_block.get('cognicode_sha256')}` / "
        f"`{env_block.get('mcp_sha256')}`",
        f"- tree revision: `{env_block['head']}`",
        f"- environment: {env.get('platform', 'unknown')}, "
        f"{env.get('cpu_count')} CPUs, {env.get('mem_total_gib')} GiB RAM, "
        f"python {env.get('python')}",
        f"- started at: {env_block.get('started_at')}"
        + (f", duration: {duration:.1f}s"
           if isinstance(duration, (int, float)) else ""),
        f"- not measurable here: {NOT_MEASURABLE}",
        "",
        "Timing statistics describe the recorded N only: p50 is the median and "
        "p95 is nearest-rank (equal to the maximum whenever N < 20). With small "
        "N this run does not claim tail stability.",
        "",
        "| cell | N | median p50 | p95 | max | first diag p50 (s) "
        "| cpu p50 (s) | rss p95 (MiB) |",
        "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for name, data in report.cells.items():
        main_stats = data.get("wall") or data.get("latency") or {}
        rss_stats = data.get("rss") or data.get("rss_rusage") or {}
        cpu_stats = data.get("cpu") or {}
        diag_stats = cell_stats(data.get("runs") or [], "first_diagnostic_s")
        rss_p95 = rss_stats.get("p95")
        if rss_p95 is None and isinstance(data.get("rss_peak_mib"), (int, float)):
            rss_p95 = data["rss_peak_mib"]
        lines.append(
            f"| {name} | {main_stats.get('n', '-')} "
            f"| {fmt(main_stats.get('p50'))} | {fmt(main_stats.get('p95'))} "
            f"| {fmt(main_stats.get('max'))} | {fmt(diag_stats.get('p50'))} "
            f"| {fmt(cpu_stats.get('p50'))} "
            f"| {fmt(rss_p95, 1)} |")
    lines += [
        "",
        "| cell | runs | constructor calls (sum over N) | source reads (sum over N) "
        "| pending evaluated (sum over N) | allocs (sum over N) | alloc MiB (sum over N) |",
        "| --- | --- | --- | --- | --- | --- | --- |",
    ]
    for name, data in report.cells.items():
        cs = counter_summary(data)
        if cs["pending_evaluated"] is not None:
            pending = fmt_int(cs["pending_evaluated"])
        elif cs["pending_reason"]:
            pending = f"NOT_RUN ({cs['pending_reason']})"
        else:
            pending = "NOT_RUN"
        alloc_mib = (f"{cs['alloc_bytes'] / (1024 * 1024):.1f}"
                     if cs["alloc_bytes"] is not None else "NOT_RUN")
        lines.append(
            f"| {name} | {cs['runs']} | {fmt_int(cs['graph_builds'])} "
            f"| {fmt_int(cs['files_read'])} | {pending} "
            f"| {fmt_int(cs['alloc_count'])} | {alloc_mib} |")
    if report.not_run:
        lines += ["", "## NOT_RUN", "",
                  "| cell | item | reason |", "| --- | --- | --- |"]
        for entry in report.not_run:
            reason = entry["reason"].replace("|", "\\|").replace("\n", " ")
            lines.append(f"| {entry['cell']} | {entry['item']} | {reason} |")
    lines += ["", "## Checks", "",
              "| cell | check | status | detail |",
              "| --- | --- | --- | --- |"]
    for chk in report.checks:
        detail = chk["detail"].replace("|", "\\|").replace("\n", " ")[:220]
        lines.append(f"| {chk['cell']} | {chk['check']} | {chk['status']} | {detail} |")
    return "\n".join(lines) + "\n"


def sha256_of(path: Path) -> str:
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


FULL_MATRIX_CELLS = (
    "cli-parent-reject-copies0", "cli-parent-reject-copies1",
    "cli-parent-reject-copies8", "cli-parent-reject-copies81",
    "cli-find-active", "cli-find-main", "cli-find-no-result",
    "cli-find-big-marked", "cli-find-big-unmarked-reject",
    "mcp-find-active", "mcp-find-no-result", "mcp-find-parent-reject",
    "mcp-trace-cold-nocache", "mcp-trace-warm-cache",
    "mcp-trace-version-change", "mcp-find-big-marked",
)
QUICK_NOT_RUN_REASON = (
    "quick suite uses the minimal tree with event barriers; the "
    "0/1/8/81-worktree and >20000-entry matrix is kept for "
    "integration/traversal changes (run without --quick)")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cognicode", default=None)
    parser.add_argument("--mcp-bin", default=None)
    parser.add_argument("--reps", type=int, default=REPS_DEFAULT)
    parser.add_argument("--quick", action="store_true",
                        help="minimal tree with event barriers; full matrix NOT_RUN")
    parser.add_argument("--out", default=None,
                        help="write the full JSON record here")
    args = parser.parse_args()
    started_monotonic = time.monotonic()
    repo = Path(__file__).resolve().parents[2]
    cli_bin = Path(args.cognicode).resolve() if args.cognicode else (
        repo / "target" / "release" / "cognicode")
    mcp_bin = Path(args.mcp_bin).resolve() if args.mcp_bin else (
        repo / "target" / "release" / "cognicode-mcp")
    for label, path in (("cognicode", cli_bin), ("cognicode-mcp", mcp_bin)):
        if not path.is_file():
            print(f"missing binary: {label} at {path}", file=sys.stderr)
            return 2
    version_out = sp.run([str(cli_bin), "--version"], capture_output=True,
                         text=True, timeout=30).stdout.strip()
    if BINARY_VERSION not in version_out:
        print(f"unexpected binary version: {version_out!r} "
              f"(harness expects {BINARY_VERSION})", file=sys.stderr)
        return 2
    try:
        head = sp.run(["git", "-C", str(repo), "rev-parse", "HEAD"],
                      capture_output=True, text=True, timeout=30
                      ).stdout.strip() or "unknown"
    except (OSError, sp.TimeoutExpired):
        head = "unknown"
    env_block = {
        "cognicode": str(cli_bin), "mcp": str(mcp_bin),
        "version": BINARY_VERSION, "head": head, "reps": args.reps,
        "mode": "quick" if args.quick else "full",
        "environment": environment_snapshot(),
        "cognicode_sha256": sha256_of(cli_bin),
        "mcp_sha256": sha256_of(mcp_bin),
        "started_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "thresholds": {
            "reject_p95_max_s": REJECT_P95_MAX_S,
            "find_p50_max_s": FIND_P50_MAX_S, "find_p95_max_s": FIND_P95_MAX_S,
            "rss_p95_max_mib": RSS_P95_MAX_MIB,
            "trace_cold_p95_max_s": TRACE_COLD_P95_MAX_S,
            "trace_warm_p95_max_s": TRACE_WARM_P95_MAX_S,
            "big_p95_max_s": BIG_P95_MAX_S, "big_rss_max_mib": BIG_RSS_MAX_MIB,
            "retained_max_mib": RETAINED_MAX_MIB,
            "rss_abort_mib": RSS_ABORT_MIB, "entry_limit": ENTRY_LIMIT,
            "start_deadline_s": START_DEADLINE_S,
            "cancel_end_deadline_s": CANCEL_END_DEADLINE_S,
            "kill_active_deadline_s": KILL_ACTIVE_DEADLINE_S,
            "read_quiet_s": READ_QUIET_S,
        },
    }
    report = Report()
    failures: list[str] = []

    def guarded(label: str, fn) -> None:
        try:
            fn()
        except Exception as exc:  # keep the essay alive; record honestly
            import traceback
            failures.append(f"{label}: {exc!r}")
            report.check(label, "cell completed without harness error", False,
                         traceback.format_exc()[-600:].replace("\n", " "))

    with tempfile.TemporaryDirectory(prefix="fsq09-") as td:
        base = Path(td)
        home = base / "home"
        home.mkdir()
        fixture_env = base_env(home)
        trace_ws = build_trace_workspace(base)
        cli_home = base / "cli-homes"
        cli_home.mkdir()
        mcp_work = base / "mcp-work"
        mcp_work.mkdir()
        if args.quick:
            cancel_ws = build_cancel_workspace(base)
            guarded("cli-find-v1", lambda: cli_find_v1(
                cli_bin, trace_ws, cli_home, args.reps, report))
            guarded("cli-minimal", lambda: cli_minimal_cells(
                cli_bin, trace_ws, cli_home, args.reps, report))
            guarded("cli-trace", lambda: cli_trace(
                cli_bin, trace_ws, cli_home, args.reps, report))
            guarded("mcp-find-v1", lambda: mcp_find_v1(
                mcp_bin, trace_ws, mcp_work, args.reps, report))
            guarded("mcp-minimal", lambda: mcp_minimal_cells(
                mcp_bin, trace_ws, mcp_work, args.reps, report))
            guarded("mcp-cancel-minimal", lambda: cancel_cell(
                mcp_bin, cancel_ws, mcp_work, report, quick=True,
                watch_dir=cancel_ws))
            guarded("cli-kill-minimal", lambda: cli_kill_cell(
                cli_bin, trace_ws, mcp_work, report, quick=True,
                symbol="caller",
                small_args=["find", "--symbol", "caller", "--format", "json"],
                small_marker="caller"))
            for cell in FULL_MATRIX_CELLS:
                report.skip(cell, "full matrix", QUICK_NOT_RUN_REASON)
        else:
            topologies = {}
            for copies in (0, 1, 8, 81):
                scale_base = base / f"scale{copies}"
                scale_base.mkdir()
                topologies[copies] = build_topology(scale_base, copies, fixture_env)
            topo81 = topologies[81]
            big_marked = build_big_tree(base, marked=True)
            big_unmarked = build_big_tree(base, marked=False)
            for copies in (0, 1, 8, 81):
                guarded(f"cli-parent-reject-copies{copies}",
                        lambda c=copies: cli_parent_reject(
                            cli_bin, topologies[c], cli_home, args.reps, report))
            guarded("cli-chosen", lambda: cli_chosen_find(
                cli_bin, topo81, cli_home, args.reps, report))
            guarded("cli-no-result", lambda: cli_no_result(
                cli_bin, topo81, cli_home, args.reps, report))
            guarded("cli-find-v1", lambda: cli_find_v1(
                cli_bin, trace_ws, cli_home, args.reps, report))
            guarded("cli-minimal", lambda: cli_minimal_cells(
                cli_bin, trace_ws, cli_home, args.reps, report))
            guarded("cli-trace", lambda: cli_trace(
                cli_bin, trace_ws, cli_home, args.reps, report))
            guarded("cli-big", lambda: cli_big(
                cli_bin, big_marked, big_unmarked, cli_home, args.reps, report))
            guarded("mcp-find-v1", lambda: mcp_find_v1(
                mcp_bin, trace_ws, mcp_work, args.reps, report))
            guarded("mcp-minimal", lambda: mcp_minimal_cells(
                mcp_bin, trace_ws, mcp_work, args.reps, report))
            guarded("mcp-cells", lambda: mcp_cells(
                mcp_bin, topo81, trace_ws, big_marked, mcp_work, args.reps,
                report))
            guarded("mcp-cancel-recovery", lambda: cancel_cell(
                mcp_bin, big_marked, mcp_work, report, quick=False))
            guarded("cli-kill-recovery", lambda: cli_kill_cell(
                cli_bin, big_marked, mcp_work, report, quick=False,
                symbol="Journey",
                small_args=["inspect", "--file", "pkg000/journey.go",
                            "--format", "json"],
                small_marker="Journey"))

    env_block["duration_s"] = time.monotonic() - started_monotonic
    env_block["finished_at"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    record = {"env": env_block, "mode": env_block["mode"],
              "cells": report.cells, "checks": report.checks,
              "not_run": report.not_run, "harness_failures": failures,
              "not_measurable": NOT_MEASURABLE}
    if args.out:
        Path(args.out).write_text(json.dumps(record, indent=1, default=str))
    print(render_markdown(report, env_block))
    failed = [c for c in report.checks if c["status"] == "FAIL"] or failures
    print(f"FSQ09_RESULT: {'FAIL' if failed else 'PASS'} "
          f"({len(report.checks)} checks, {len(failures)} harness failures)")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
