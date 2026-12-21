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

What this instrument can and cannot attribute is declared in its output:
constructor calls are external proxies (rebuild announcement, snapshot
creation), allocations are not measurable without an allocator trace, and
the ``pending`` facts of the declaration contract (v2) are *not evaluated*,
never a measured zero.

Usage:
    python3 scripts/measure/fsq09_worktree_load.py \
        [--cognicode target/release/cognicode] \
        [--mcp-bin target/release/cognicode-mcp] \
        [--reps 7] [--out results.json]
"""
from __future__ import annotations

import argparse
import json
import math
import os
import queue
import shutil
import signal
import statistics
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

NOT_MEASURABLE = (
    "constructor call count (external proxies only: rebuild announcement "
    "and snapshot creation); allocations (no allocator trace); pending "
    "facts in the v2 declaration contract (not evaluated, never zero)"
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
    start = time.monotonic()
    first_any: float | None = None
    first_rebuilding: float | None = None
    sampled_peak_kib: int | None = None
    aborted: str | None = None
    stop_poll = threading.Event()

    child = sp.Popen(
        [str(binary), *args], cwd=cwd, env=env, stdin=sp.DEVNULL,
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
    os.unlink(out_path)
    os.unlink(err_path)
    return {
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

    def __init__(self, binary: Path, cwd: Path, env: dict, stderr_path: Path):
        self.stderr_path = stderr_path
        self._err_fd = open(stderr_path, "wb")
        start = time.monotonic()
        self.proc = sp.Popen(
            [str(binary), "--cwd", str(cwd)], stdin=sp.PIPE, stdout=sp.PIPE,
            stderr=self._err_fd, env=env, start_new_session=True, text=True,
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

    def call(self, tool: str, arguments: dict,
             timeout_s: float = TIMEOUT_MCP_S) -> dict:
        rid = self._alloc_id()
        start = time.monotonic()
        self._send({"jsonrpc": "2.0", "id": rid, "method": "tools/call",
                    "params": {"name": tool, "arguments": arguments}})
        msg = self._wait_id(rid, timeout_s)
        end = time.monotonic()
        with self._lock:
            first = self._first_byte_at.get(rid)
        return {
            "latency_s": end - start,
            "first_byte_s": (first - start) if first is not None else None,
            "response": msg,
            "request_id": rid,
            "timed_out": msg is None,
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
    return {k: run.get(k) for k in MEASURE_KEYS}


class Report:
    def __init__(self) -> None:
        self.checks: list[dict] = []
        self.cells: dict[str, dict] = {}

    def check(self, cell: str, name: str, ok: bool, detail: str = "") -> None:
        self.checks.append({"cell": cell, "check": name,
                            "status": "PASS" if ok else "FAIL",
                            "detail": detail})

    def cell(self, name: str, data: dict) -> None:
        self.cells[name] = data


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
            runs.append({**clip(r), "problems": problems,
                         "files_examined": (payload or {}).get("declarations", {}).get("files_examined"),
                         "bytes_examined": (payload or {}).get("declarations", {}).get("bytes_examined")})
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
        runs.append({**clip(r), "problems": problems})
        report.check(cell, f"rep{i} honest absence (complete, no locations)",
                     not problems and r["rc"] == 0, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s")})


def cli_trace(binary: Path, ws: Path, home_root: Path,
              reps: int, report: Report) -> None:
    args = ["trace", "--symbol", "caller"]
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
        runs.append({**clip(r), "problems": problems, "snapshots": len(snaps)})
        report.check(cell, f"rep{i} cold build answers and snapshots",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s"),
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
    runs = []
    for i in range(reps):
        before = snapshot_files(seq_home)
        r = run_cli(binary, args, ws, base_env(seq_home), TIMEOUT_TRACE_COLD_S)
        after = snapshot_files(seq_home)
        problems = []
        if r["rc"] != 0 or r["stdout"] != reference_stdout:
            problems.append("warm answer differs from cold answer")
        if REBUILDING in r["stderr"]:
            problems.append("warm run announced a rebuild")
        if [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]:
            problems.append("snapshot rewritten on warm run (constructor ran)")
        runs.append({**clip(r), "problems": problems})
        report.check(cell, f"rep{i} served without rebuild",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s")})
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
        if r["rc"] != 0 or r["stdout"] != reference_stdout:
            problems.append("rebuilt answer differs from cold answer")
        if REBUILDING not in r["stderr"]:
            problems.append("rebuild not announced on stderr")
        if other_version not in r["stderr"]:
            problems.append(f"announcement does not name other analyzer {other_version}")
        if "is not served" not in r["stderr"]:
            problems.append("announcement does not say the snapshot is not served")
        if r["first_rebuilding_s"] is None:
            problems.append("no rebuild diagnostic timestamp")
        runs.append({**clip(r), "problems": problems,
                     "stderr_tail": r["stderr"][-400:]})
        report.check(cell, f"rep{i} rebuild announced, same answer",
                     not problems, "; ".join(problems))
    report.cell(cell, {"runs": runs, "wall": cell_stats(runs, "wall_s")})
    # Leave the sequential cache rebuilt and warm for any later cell.
    snap_path.write_bytes(pristine)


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
        runs.append({**clip(r), "problems": problems,
                     "files_examined": (payload or {}).get("declarations", {}).get("files_examined")})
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


def mcp_daemon(binary: Path, cwd: Path, home: Path, err_path: Path) -> McpDaemon:
    home.mkdir(parents=True, exist_ok=True)
    return McpDaemon(binary, cwd, base_env(home), err_path)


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
            runs.append({"latency_s": r["latency_s"],
                         "first_byte_s": r["first_byte_s"], "problems": problems})
            report.check(cell, f"rep{i} v2 single own declaration",
                         not problems, "; ".join(problems))
        snaps = snapshot_files(home)
        report.check(cell, "no snapshot created by ordinary find",
                     not snaps, f"{snaps}")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "init_s": daemon.init_s,
                           "rss_peak_mib": daemon.rss_peak_mib()})
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close["live_after_stop"] == 0, f"{close['live_after_stop']}")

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
            runs.append({"latency_s": r["latency_s"], "problems": problems})
            report.check(cell, f"rep{i} honest absence", not problems,
                         "; ".join(problems))
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s")})
    finally:
        daemon.close()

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
            runs.append({"latency_s": r["latency_s"], "rejected": rejected,
                         "error_tail": text[-300:]})
            report.check(cell, f"rep{i} parent rejected without snapshot",
                         rejected and clean, text[-300:])
        finally:
            daemon.close()
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s")})
    stats = cell_stats(runs, "latency_s")
    report.check(cell, "p95 latency < 5s",
                 stats["p95"] is not None and stats["p95"] < REJECT_P95_MAX_S,
                 f"p95={stats['p95']}")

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
            runs.append({"latency_s": r["latency_s"],
                         "first_byte_s": r["first_byte_s"], "ok": ok,
                         "snapshots": len(snapshot_files(home))})
            report.check(cell, f"rep{i} cold trace answers and snapshots", ok,
                         f"payload={'caller' in json.dumps(payload or {})}")
        finally:
            daemon.close()
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s")})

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
            runs.append({"latency_s": r["latency_s"], "ok": ok})
            report.check(cell, f"rep{i} warm trace answers", ok, "")
        after = snapshot_files(home)
        rewritten = [s["mtime_ns"] for s in before] != [s["mtime_ns"] for s in after]
        report.check(cell, "setup call built the graph (snapshot exists)",
                     prime_ok and len(before) == 1, f"before={before}")
        report.check(cell, "warm calls do not rewrite the snapshot", not rewritten,
                     f"before={before} after={after}")
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s")})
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
            runs.append({"latency_s": r["latency_s"], "answered": answered,
                         "snapshot_rewritten": rewritten})
            report.check(cell, f"rep{i} tampered snapshot not served; answer correct",
                         answered and rewritten,
                         f"answered={answered} rewritten={rewritten}")
        finally:
            close_info = daemon.close()
        tail = close_info.get("stderr_tail", "")
        if len(runs) > i:
            runs[-1]["rebuild_warned"] = "another analyzer" in tail
    report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s")})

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
            runs.append({"latency_s": r["latency_s"], "problems": problems,
                         "files_examined": (payload or {}).get("declarations", {}).get("files_examined")})
            report.check(cell, f"rep{i} big marked tree searched", not problems,
                         "; ".join(problems))
        peak = daemon.rss_peak_mib()
        report.cell(cell, {"runs": runs, "latency": cell_stats(runs, "latency_s"),
                           "rss_peak_mib": peak})
        report.check(cell, "daemon rss peak < 2 GiB",
                     peak is not None and peak < BIG_RSS_MAX_MIB, f"peak={peak} MiB")
    finally:
        daemon.close()


def cancel_cell(binary: Path, big_marked: Path, work: Path,
                report: Report) -> None:
    """Cancel a graph build in MCP, then answer a small query (AC4/R6)."""
    cell = "mcp-cancel-recovery"
    home = work / "home-mcp-cancel"
    daemon = mcp_daemon(binary, big_marked, home, work / "mcp-cancel.err")
    try:
        time.sleep(0.3)
        baseline = daemon.rss_now_mib()
        rid = daemon.fire_async("trace", {"symbol": "Journey"})
        time.sleep(0.5)
        daemon.cancel(rid)
        insp = daemon.call("inspect", {"file": "pkg000/journey.go"}, 30.0)
        payload = mcp_result_payload(insp["response"])
        semantics_ok = (payload is not None
                        and "Journey" in json.dumps(payload))
        latency_ok = insp["latency_s"] < 5.0 and not insp["timed_out"]
        # Let the cancelled build reach its observable end state.
        trace_response = daemon.poll_id(rid, 30.0)
        if trace_response is None:
            outcome = "no-response-30s"
        elif "error" in trace_response:
            outcome = "error-response"
        else:
            result = trace_response.get("result") or {}
            outcome = "isError" if result.get("isError") else "completed"
        time.sleep(1.0)
        settled = daemon.rss_now_mib()
        peak = daemon.rss_peak_mib()
        retained = (settled - baseline) if (settled is not None and baseline is not None) else None
        temporary = (peak - baseline) if (peak is not None and baseline is not None) else None
        report.cell(cell, {
            "baseline_rss_mib": baseline,
            "peak_rss_mib": peak,
            "settled_rss_mib": settled,
            "retained_above_baseline_mib": retained,
            "temporary_peak_above_baseline_mib": temporary,
            "trace_outcome": outcome,
            "inspect_latency_s": insp["latency_s"],
            "inspect_semantics_ok": semantics_ok,
        })
        report.check(cell, "small query correct and fast after cancel",
                     semantics_ok and latency_ok,
                     f"latency={insp['latency_s']:.3f}s outcome={outcome}")
        report.check(cell, "retained rss <= baseline + 1 GiB after settle",
                     retained is not None and retained <= RETAINED_MAX_MIB,
                     f"retained={retained} temporary_peak={temporary}")
    finally:
        close = daemon.close()
    report.check(cell, "zero live own jobs after daemon stop",
                 close["live_after_stop"] == 0, f"{close['live_after_stop']}")


def cli_kill_cell(binary: Path, big_marked: Path, work: Path,
                  report: Report) -> None:
    """SIGTERM a CLI graph build; group must die, next small query must work."""
    cell = "cli-kill-recovery"
    home = work / "home-cli-kill"
    home.mkdir(parents=True, exist_ok=True)
    env = base_env(home)
    out_fd, out_path = tempfile.mkstemp(prefix="fsq09-kill-out-")
    err_fd, err_path = tempfile.mkstemp(prefix="fsq09-kill-err-")
    child = sp.Popen([str(binary), "trace", "--symbol", "Journey"],
                     cwd=big_marked, env=env, stdin=sp.DEVNULL,
                     stdout=out_fd, stderr=err_fd, start_new_session=True)
    os.close(out_fd)
    os.close(err_fd)
    time.sleep(0.5)
    was_running = child.poll() is None
    if was_running:
        kill_group(child.pid)
        try:
            _, status, _ = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
        except ChildProcessError:
            child.wait()
    deadline = time.monotonic() + 2.0
    while group_alive(child.pid) and time.monotonic() < deadline:
        time.sleep(0.02)
    members = live_members(child.pid)
    os.unlink(out_path)
    os.unlink(err_path)
    small_home = work / "home-cli-kill-small"
    small_home.mkdir(parents=True, exist_ok=True)
    small = run_cli(binary, ["inspect", "--file", "pkg000/journey.go",
                             "--format", "json"],
                    big_marked, base_env(small_home), TIMEOUT_FIND_S)
    small_ok = small["rc"] == 0 and "Journey" in small["stdout"]
    report.cell(cell, {"build_was_running_at_kill": was_running,
                       "killed_rc": child.returncode,
                       "live_after_stop": members,
                       "small_query_wall_s": small["wall_s"],
                       "small_query_ok": small_ok})
    report.check(cell, "own group empty within 2s of stop",
                 members == 0, f"members={members} was_running={was_running}")
    report.check(cell, "small query correct and <5s after kill",
                 small_ok and small["wall_s"] < 5.0,
                 f"wall={small['wall_s']:.3f}s rc={small['rc']}")


def fmt(v: float | None, digits: int = 3) -> str:
    return "-" if v is None else f"{v:.{digits}f}"


def render_markdown(report: Report, env_block: dict) -> str:
    lines = [
        "# FSQ-09 measurement run",
        "",
        f"- binaries: `{env_block['cognicode']}` / `{env_block['mcp']}` "
        f"(version {env_block['version']})",
        f"- tree revision: `{env_block['head']}`",
        f"- repetitions per timed cell: {env_block['reps']} "
        "(p95 = nearest-rank, i.e. the cell maximum at this N)",
        f"- not measurable here: {NOT_MEASURABLE}",
        "",
        "| cell | n | wall/latency p50 (s) | p95 (s) | cpu p50 (s) | rss p95 (MiB) |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for name, data in report.cells.items():
        main_stats = data.get("wall") or data.get("latency") or {}
        rss_stats = data.get("rss") or data.get("rss_rusage") or {}
        cpu_stats = data.get("cpu") or {}
        rss_p95 = rss_stats.get("p95")
        if rss_p95 is None and isinstance(data.get("rss_peak_mib"), (int, float)):
            rss_p95 = data["rss_peak_mib"]
        lines.append(
            f"| {name} | {main_stats.get('n', '-')} | {fmt(main_stats.get('p50'))} "
            f"| {fmt(main_stats.get('p95'))} | {fmt(cpu_stats.get('p50'))} "
            f"| {fmt(rss_p95, 1)} |")
    lines += ["", "| cell | check | status | detail |",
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


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cognicode", default=None)
    parser.add_argument("--mcp-bin", default=None)
    parser.add_argument("--reps", type=int, default=REPS_DEFAULT)
    parser.add_argument("--out", default=None,
                        help="write the full JSON record here")
    args = parser.parse_args()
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
        topologies = {}
        for copies in (0, 1, 8, 81):
            scale_base = base / f"scale{copies}"
            scale_base.mkdir()
            topologies[copies] = build_topology(scale_base, copies, fixture_env)
        topo81 = topologies[81]
        big_marked = build_big_tree(base, marked=True)
        big_unmarked = build_big_tree(base, marked=False)
        trace_ws = build_trace_workspace(base)
        cli_home = base / "cli-homes"
        cli_home.mkdir()
        mcp_work = base / "mcp-work"
        mcp_work.mkdir()
        for copies in (0, 1, 8, 81):
            guarded(f"cli-parent-reject-copies{copies}",
                    lambda c=copies: cli_parent_reject(
                        cli_bin, topologies[c], cli_home, args.reps, report))
        guarded("cli-chosen", lambda: cli_chosen_find(
            cli_bin, topo81, cli_home, args.reps, report))
        guarded("cli-no-result", lambda: cli_no_result(
            cli_bin, topo81, cli_home, args.reps, report))
        guarded("cli-trace", lambda: cli_trace(
            cli_bin, trace_ws, cli_home, args.reps, report))
        guarded("cli-big", lambda: cli_big(
            cli_bin, big_marked, big_unmarked, cli_home, args.reps, report))
        guarded("mcp-cells", lambda: mcp_cells(
            mcp_bin, topo81, trace_ws, big_marked, mcp_work, args.reps, report))
        guarded("mcp-cancel-recovery", lambda: cancel_cell(
            mcp_bin, big_marked, mcp_work, report))
        guarded("cli-kill-recovery", lambda: cli_kill_cell(
            cli_bin, big_marked, mcp_work, report))

    record = {"env": env_block, "cells": report.cells,
              "checks": report.checks, "harness_failures": failures,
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
