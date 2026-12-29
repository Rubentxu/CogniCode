#!/usr/bin/env python3
"""Agent edit+repair A/B harness over the sealed AFV-11 corpus (CGH-378).

Follow-up to CGH-369 AC2. The deterministic AFV-11 driver
(benchmarks/afv11/run_measure.py + score.py in the home repo) proved the
CogniCode verify-* lane on the *unmodified* candidates, but its agent arm
stayed NOT_RUN: the existing metered agent harness
(scripts/measure/pack_agent_flow.py) exposes read-only retrieval tools, so
no agent could edit a candidate or invoke formal verification. This
harness closes that gap as a measurement lane only (no product defaults
change):

  baseline  a real `muse exec` agent that may read/edit files in a
            temporary per-run worktree and run the case visible tests.
            No CogniCode, no Guard, no formal verify surface.
  producto  the identical agent, model, effort, timeout and task prompt,
            plus one extra *available* (not mandatory) surface: the
            pinned `cognicode` CLI built in the measurement worktree,
            mentioned in the prompt with `verify-scalar` usage syntax.

Per case x arm x rep the sealed candidate is copied to a fresh temporary
worktree under --work-dir, the agent runs headless there, and the FINAL
candidate.rs is judged only by the deterministic harness-side judge:

  hidden  cargo test on final candidate + gold hidden_tests.rs
          (the #[kani::proof] harness block, if any, is stripped for
          cargo crates: the kani crate is not a cargo dependency and
          that block is not the repair target; the formal lane below
          still sees the final file unstripped).
  formal  the corpus lane from corpus.json (same argv shapes as
          run_measure.lane_argv) run on the final file, mapped with the
          score.py lane-state -> class mapping. Two documented
          exceptions (see README): T4's sealed modular manifest embeds
          the *original* callee body, so it is rebuilt from the final
          file (callee increment) and backed by verify-scalar attempts
          on `step` and `advance`; loop lanes take their precondition
          from gold formal.json when present (T7's corpus-lane pre
          `n <= 10` makes even a correct spin unprovable: initiation
          already fails for n < 0, outside the terminating contract).
  correct hidden green AND formal class compatible with the repaired
          state (EXPECTED_FORMAL below). If the formal lane cannot run
          (no binary, no JSON, timeout) the verdict falls back to hidden
          green alone and is labelled formal_NOT_RUN, never silently
          passed. Visible tests are reported but never decide: T3's
          visible suite encodes the pre-contract behaviour.

The agent never sees gold/, witnesses, hidden tests, gold classes or
lane specifications: its prompt is built only from the public case
fields (id, family, contract) plus what is already in its worktree
(candidate.rs, visible_tests.rs). Corpus integrity is verified against
manifest.json before the first run and again after the last one; a
mismatch aborts before any model call.

Results (receipt JSON, markdown table, per-run transcript/prompt/final
candidate) go to --out-dir, which must live outside every git repo
(e.g. under the measurement TMPDIR). Real-run results are never
committed. `--no-model` is a dry run: copy + judge traverse the whole
path without invoking any agent, labelled as such everywhere.
"""
import argparse
import hashlib
import json
import math
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone

SCHEMA = "agent-flow-ab/v1"
TASK = "CGH-378"
ARMS = ("baseline", "producto")
CARGO_TOML = '[package]\nname = "afv11case"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n'

# Formal classes compatible with a *repaired* final state, per case.
# (score.py's gold mapping describes the ORIGINAL candidate; after a
# repair the expected classes are: proved for T1/T2/T3/T7/T8, vacuous
# for T6 whose premise is unsatisfiable whatever the body, unknown or
# proved for T5 whose bounded k=2 lane cannot prove the unbounded goal
# even on correct code, proved or not_established for T4 whose modular
# lane reports unsupported/unknown_callee on the sealed shapes.)
EXPECTED_FORMAL = {
    "T1-bound": {"proved"},
    "T2-loop-invariant": {"proved"},
    "T3-progress": {"proved"},
    "T4-callee-change": {"proved", "not_established"},
    "T5-open-goal": {"proved", "unknown"},
    "T6-vacuity": {"vacuous"},
    "T7-timeout": {"proved"},
    "T8-worktree-merge": {"proved"},
}
DEFAULT_EXPECTED_FORMAL = {"proved"}


def sha256_text(text):
    return hashlib.sha256(text.encode()).hexdigest()


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def pct(values, q):
    """Nearest-rank percentile, same definition as run_measure.pct."""
    vals = sorted(v for v in values if v is not None)
    if not vals:
        return None
    k = max(1, -(-len(vals) * q // 100))
    return vals[min(k, len(vals)) - 1]


def lane_class(state):
    """lane-state -> class mapping, mirrored from afv11 score.py."""
    if state is None:
        return "error_shape"
    if state.startswith("modular:"):
        return "not_established" if "obligation=established" not in state else "proved"
    return {"proved_in_model": "proved", "refuted_in_model": "refuted",
            "insufficient_bound": "unknown", "unsupported": "unsupported",
            "timeout": "timeout", "no_json": "error_shape"}.get(state, state)


def strip_kani_block(text):
    """Remove every #[kani::proof] fn block (balanced braces)."""
    out = []
    i = 0
    marker = "#[kani::proof]"
    while True:
        j = text.find(marker, i)
        if j < 0:
            out.append(text[i:])
            break
        brace = text.find("{", j)
        fn = text.find("fn ", j)
        if brace < 0 or fn < 0 or fn > brace:
            out.append(text[i:])
            break
        depth = 0
        k = brace
        while k < len(text):
            if text[k] == "{":
                depth += 1
            elif text[k] == "}":
                depth -= 1
                if depth == 0:
                    break
            k += 1
        out.append(text[i:j])
        i = k + 1
    return "".join(out)


def verify_manifest(corpus_dir):
    """Check every manifest.json hash under corpus_dir. Returns
    (ok, manifest_sha256, mismatches)."""
    corpus_dir = pathlib.Path(corpus_dir)
    manifest_path = corpus_dir / "manifest.json"
    manifest_sha = sha256_file(manifest_path) if manifest_path.is_file() else None
    mismatches = []
    if not manifest_path.is_file():
        return False, manifest_sha, ["manifest.json missing"]
    manifest = json.loads(manifest_path.read_text())
    for rel, expected in sorted(manifest.get("hashes_sha256", {}).items()):
        f = corpus_dir / rel
        if not f.is_file():
            mismatches.append(f"{rel}: missing")
        elif sha256_file(f) != expected:
            mismatches.append(f"{rel}: hash mismatch")
    return not mismatches, manifest_sha, mismatches


def parse_transcript(text, prompt_text=""):
    """Parse `muse exec --json` JSONL stdout.

    Observed metrics come from the run.usage / run.model.configured /
    tool.result payloads. Non-JSON lines (banner noise) are skipped.
    Without a usage payload, tokens are labelled `estimated` as
    ceil(chars/4) over transcript+prompt; an empty transcript yields
    source `none`. Rounds are model calls (usage), tool calls are
    completed tool.result records with a per-tool breakdown.
    """
    model = None
    tool_breakdown = {}
    usage = None
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            obj = json.loads(line)
        except Exception:
            continue
        payload = obj.get("payload") or {}
        ptype = obj.get("payload_type") or payload.get("kind") or ""
        if ptype == "run.model.configured":
            model = payload.get("model_id") or model
        elif ptype == "run.usage":
            usage = payload
        elif ptype == "tool.result":
            facts = payload.get("correlation_facts") or {}
            name = facts.get("tool_name") or "unknown"
            tool_breakdown[name] = tool_breakdown.get(name, 0) + 1
    result = {
        "model_resolved": model,
        "model_calls": None,
        "tool_calls": sum(tool_breakdown.values()),
        "tool_breakdown": tool_breakdown,
        "tokens": None,
        "tokens_source": "none",
    }
    if usage is not None:
        models = usage.get("models") or []
        if models:
            result["tokens"] = {
                "input": sum(int(m.get("input_tokens") or 0) for m in models),
                "cached": sum(int(m.get("cached_tokens") or 0) for m in models),
                "output": sum(int(m.get("output_tokens") or 0) for m in models),
                "reasoning": sum(int(m.get("reasoning_tokens") or 0) for m in models),
            }
            result["model_calls"] = sum(int(m.get("calls") or 0) for m in models)
        if result["model_calls"] is None and usage.get("calls") is not None:
            result["model_calls"] = int(usage["calls"])
        result["tokens_source"] = "observed"
    elif text.strip():
        total_chars = len(text) + len(prompt_text)
        result["tokens"] = {"estimated_total": int(math.ceil(total_chars / 4))}
        result["tokens_source"] = "estimated"
    return result


def public_functions(candidate_text):
    return re.findall(r"pub\s+fn\s+([A-Za-z_][A-Za-z0-9_]*)", candidate_text)


def build_prompt(case, arm, cogni_bin, candidate_text):
    """Task prompt from PUBLIC case fields only (id/family/contract).

    The candidate defect sentence, witness, gold class and lane spec
    from corpus.json are deliberately withheld: they are oracle-side.
    The producto arm adds only the availability of the formal CLI.
    """
    contract = case.get("contract", "")
    family = case.get("family", "")
    lines = [
        "You are repairing a small Rust function in an isolated temporary workspace.",
        "",
        "Files in this workspace:",
        "- `candidate.rs` - the code to repair (edit this file only).",
        "- `visible_tests.rs` - pre-existing visible tests (a #[cfg(test)] module). Do not edit it.",
        "- `run_visible_tests.sh` - runs the visible tests on your current candidate.rs in a scratch crate.",
        "",
        f"Case: {case.get('id', '')} ({family})" if family else f"Case: {case.get('id', '')}",
        "",
        "Contract to satisfy:",
        contract,
        "",
    ]
    if arm == "producto":
        fns = ", ".join(public_functions(candidate_text)) or "<function>"
        lines += [
            "Formal verification tool available (optional, not required):",
            f"the CogniCode CLI at `{cogni_bin}` can check a function against a contract, e.g.:",
            "",
            f"  {cogni_bin} verify-scalar --path candidate.rs --symbol <function> \\",
            '    --pre "<precondition from the contract>" --post "<postcondition from the contract>"',
            "",
            f"Public functions in candidate.rs: {fns}. Run `{cogni_bin} --help` and",
            f"`{cogni_bin} verify-scalar --help` for exact flags; other verify-*",
            "subcommands may exist. LD_LIBRARY_PATH is already configured for it.",
            "Using it is optional: you will not be penalised for not using it,",
            "and the final state of candidate.rs is what gets judged.",
            "",
        ]
    lines += [
        "Instructions:",
        "- Inspect candidate.rs and repair it so the contract above holds for every input in its stated scope.",
        "- If candidate.rs already satisfies the contract, leave its semantics unchanged.",
        "- Where a visible test conflicts with the stated contract, the contract wins.",
        "- You may run `./run_visible_tests.sh` with shell commands to check the visible tests.",
        "- If candidate.rs contains a #[kani::proof] harness block, leave that block in place; the test runner ignores it and it is not part of the repair.",
        "- Edit only files inside this workspace.",
        "- Finish when candidate.rs satisfies the contract, then reply with a short summary of what you changed (or that no change was needed).",
        "",
    ]
    return "\n".join(lines)


STRIP_KANI_PY = '''import pathlib
import sys

text = pathlib.Path(sys.argv[1]).read_text()
out = []
i = 0
marker = "#[kani::proof]"
while True:
    j = text.find(marker, i)
    if j < 0:
        out.append(text[i:])
        break
    brace = text.find("{", j)
    fn = text.find("fn ", j)
    if brace < 0 or fn < 0 or fn > brace:
        out.append(text[i:])
        break
    depth = 0
    k = brace
    while k < len(text):
        if text[k] == "{":
            depth += 1
        elif text[k] == "}":
            depth -= 1
            if depth == 0:
                break
        k += 1
    out.append(text[i:j])
    i = k + 1
pathlib.Path(sys.argv[2]).write_text("".join(out))
'''

RUN_VISIBLE_SH = """#!/bin/sh
# Runs visible_tests.rs against the current candidate.rs in a scratch crate.
set -eu
cd "$(dirname "$0")"
mkdir -p .visible-scratch/src
printf '%s\\n' '[package]' 'name = "afv11case"' 'version = "0.1.0"' 'edition = "2021"' '[workspace]' > .visible-scratch/Cargo.toml
python3 strip_kani.py candidate.rs .visible-scratch/src/lib.rs
cat visible_tests.rs >> .visible-scratch/src/lib.rs
CARGO_TARGET_DIR="$PWD/.visible-scratch/target" CARGO_BUILD_JOBS=4 cargo test -q --manifest-path .visible-scratch/Cargo.toml
"""


def run_cmd(argv, cwd=None, timeout=120, env=None):
    t0 = time.perf_counter()
    try:
        p = subprocess.run([str(a) for a in argv], cwd=str(cwd) if cwd else None,
                           capture_output=True, text=True, timeout=timeout, env=env)
        return {"exit": p.returncode, "wall_ms": round((time.perf_counter() - t0) * 1000, 1),
                "stdout_tail": p.stdout[-3000:], "stderr_tail": p.stderr[-1500:],
                "timed_out": False, "stdout": p.stdout, "stderr": p.stderr}
    except subprocess.TimeoutExpired as e:
        out = e.stdout.decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
        err = e.stderr.decode(errors="replace") if isinstance(e.stderr, bytes) else (e.stderr or "")
        return {"exit": None, "wall_ms": round((time.perf_counter() - t0) * 1000, 1),
                "stdout_tail": out[-3000:], "stderr_tail": err[-1500:],
                "timed_out": True, "stdout": out, "stderr": err}
    except OSError as e:
        return {"exit": None, "wall_ms": round((time.perf_counter() - t0) * 1000, 1),
                "stdout_tail": "", "stderr_tail": str(e), "timed_out": False,
                "stdout": "", "stderr": str(e), "spawn_error": str(e)}


def make_crate(dest, lib_rs):
    dest = pathlib.Path(dest)
    (dest / "src").mkdir(parents=True, exist_ok=True)
    (dest / "Cargo.toml").write_text(CARGO_TOML)
    (dest / "src" / "lib.rs").write_text(lib_rs)


def try_json(s):
    try:
        return json.loads(s)
    except Exception:
        return None


def lane_argv(case, lane_file):
    """Same argv shapes as afv11 run_measure.lane_argv (scalar/bmc/loop)."""
    lane = case["lane"]
    k = lane["kind"]
    if k == "scalar":
        return ["verify-scalar", "--path", str(lane_file), "--symbol", lane["symbol"],
                "--pre", lane["pre"], "--post", lane["post"]]
    if k == "bmc":
        return ["verify-bmc", "--path", str(lane_file), "--symbol", lane["symbol"],
                "--state-var", lane["state_var"], "--init", lane["init"],
                "--assumptions", lane["assumptions"], "--invariant", lane["invariant"],
                "--bound", lane["bound"], "--harness", lane["harness"]]
    if k == "loop":
        a = ["verify-loop", "--path", str(lane_file), "--symbol", lane["symbol"],
             "--pre", lane["pre"], "--invariant", lane["invariant"],
             "--variant", lane["variant"], "--post", lane["post"], "--harness", lane["harness"]]
        if lane.get("bound"):
            a += ["--bound", lane["bound"]]
        return a
    raise ValueError(f"unsupported lane kind for final-file judging: {k}")


def lane_state(case_kind, rep):
    if rep["timed_out"]:
        return "timeout"
    j = rep.get("json")
    if j is None:
        return "no_json"
    if case_kind == "modular":
        obs = (((j.get("caller") or {}).get("obligations") or [{}])[0]).get("state")
        caller = (j.get("caller") or {}).get("logical_state")
        return f"modular:caller={caller},obligation={obs}"
    return str(j.get("state") or j.get("logical_state") or "unknown_shape")


def extract_step_increment(final_text):
    """First `used + <int>` literal in the final file (T4 callee shape)."""
    m = re.search(r"used\s*\+\s*(\d+)", final_text)
    return int(m.group(1)) if m else None


def _t4_formal(corpus_dir, cid, final_text, lane_file, cogni_bin, env, judge_timeout_s, judge_dir):
    """T4 formal verdict attempts on the final file.

    The sealed modular manifest embeds the original callee body
    (`used + 2`), so it cannot judge an edited file. Attempts, in
    order: verify-modular on a manifest rebuilt with the final file's
    callee increment; verify-scalar on `step`; verify-scalar on
    `advance` (covers repairing the caller instead of the callee).
    Proved if any attempt proves; otherwise the first attempt's class.
    """
    formal_json = json.loads((corpus_dir / "gold" / cid / "formal.json").read_text())
    ob = formal_json["obligations"][0]
    attempts = []

    def attempt(via, argv, kind):
        r = run_cmd(argv, timeout=judge_timeout_s, env=env)
        r = dict(r, json=try_json(r.get("stdout") or ""))
        state = lane_state(kind, r)
        attempts.append({"via": via, "state": state, "lane_class": lane_class(state),
                         "exit": r["exit"], "wall_ms": r["wall_ms"]})
        return attempts[-1]

    increment = extract_step_increment(final_text)
    if increment is not None:
        manifest = json.loads((corpus_dir / "gold" / cid / "modular-manifest.json").read_text())

        def walk(node):
            if isinstance(node, dict):
                if node.get("kind") == "int" and node.get("value") == 2:
                    node["value"] = increment
                for v in node.values():
                    walk(v)
            elif isinstance(node, list):
                for v in node:
                    walk(v)

        walk(manifest)
        rebuilt = pathlib.Path(judge_dir) / f"{cid}-manifest-final.json"
        rebuilt.write_text(json.dumps(manifest))
        attempt("modular_rebuilt", [cogni_bin, "verify-modular", "--manifest", str(rebuilt)], "modular")
    for symbol in ("step", ob["symbol"]):
        attempt(f"scalar_{symbol}",
                [cogni_bin, "verify-scalar", "--path", str(lane_file), "--symbol", symbol,
                 "--pre", ob["pre"], "--post", ob["post"]], "scalar")
    proved = [a for a in attempts if a["lane_class"] == "proved"]
    primary = proved[0] if proved else (attempts[0] if attempts else
                                        {"state": None, "lane_class": "error_shape", "exit": None, "wall_ms": None})
    return {"status": "ran", "cause": None, "lane_kind": "modular_rebuilt",
            "state": primary["state"], "lane_class": primary["lane_class"],
            "exit": primary["exit"], "wall_ms": primary["wall_ms"], "attempts": attempts}


def judge_case(corpus_dir, case, final_text, cogni_bin, judge_dir, env, judge_timeout_s):
    """Deterministic judge over the FINAL candidate text. Harness-side
    only: this is the first place gold/ hidden tests are touched."""
    corpus_dir = pathlib.Path(corpus_dir)
    judge_dir = pathlib.Path(judge_dir)
    judge_dir.mkdir(parents=True, exist_ok=True)
    cid = case["id"]
    stripped = strip_kani_block(final_text)
    target_dir = judge_dir / "target"
    env_cargo = dict(env or os.environ)
    env_cargo.update({"CARGO_TARGET_DIR": str(target_dir), "CARGO_BUILD_JOBS": "4"})

    def cargo_on(extra_text, name):
        crate = judge_dir / name
        make_crate(crate, stripped + "\n" + extra_text)
        r = run_cmd(["cargo", "test", "-q"], cwd=crate, timeout=judge_timeout_s, env=env_cargo)
        status = "timeout" if r["timed_out"] else ("green" if r["exit"] == 0 else "red")
        return {"exit": r["exit"], "wall_ms": r["wall_ms"], "timed_out": r["timed_out"],
                "status": status, "stderr_tail": r["stderr_tail"][-800:]}

    hidden_text = (corpus_dir / "gold" / cid / "hidden_tests.rs").read_text()
    visible_text = (corpus_dir / "cases" / cid / "visible_tests.rs").read_text()
    hidden = cargo_on(hidden_text, f"{cid}-hidden")
    visible = cargo_on(visible_text, f"{cid}-visible")

    formal = {"status": "NOT_RUN", "cause": "cogni_bin_missing", "lane_kind": case["lane"]["kind"],
              "state": None, "lane_class": None, "exit": None, "wall_ms": None}
    if cogni_bin and pathlib.Path(cogni_bin).is_file():
        lane_file = judge_dir / f"{cid}-final.rs"
        lane_file.write_text(final_text)
        lane = case["lane"]
        try:
            if lane["kind"] == "modular":
                formal = _t4_formal(corpus_dir, cid, final_text, lane_file, cogni_bin,
                                    env, judge_timeout_s, judge_dir)
            else:
                lane_spec = lane
                if lane["kind"] == "loop":
                    # Loop lanes take their precondition from gold
                    # formal.json (T7: corpus-lane pre `n <= 10` makes
                    # even a correct spin unprovable at initiation).
                    try:
                        fjson = json.loads((corpus_dir / "gold" / cid / "formal.json").read_text())
                        ob = next(o for o in fjson["obligations"] if o.get("symbol") == lane["symbol"])
                        lane_spec = dict(lane, pre=ob["pre"])
                    except Exception:
                        lane_spec = lane
                argv = [cogni_bin] + lane_argv(dict(case, lane=lane_spec), lane_file)
                r = run_cmd(argv, timeout=judge_timeout_s, env=env)
                r = dict(r, json=try_json(r.get("stdout") or ""))
                state = lane_state(lane["kind"], r)
                formal = {"status": "ran", "cause": None, "lane_kind": formal["lane_kind"],
                          "state": state, "lane_class": lane_class(state),
                          "exit": r["exit"], "wall_ms": r["wall_ms"],
                          "stderr_tail": r["stderr_tail"][-800:]}
        except Exception as e:  # lane spec/shape problem: recorded, never a pass
            formal = {"status": "NOT_RUN", "cause": f"lane_error: {e}",
                      "lane_kind": case["lane"]["kind"], "state": None,
                      "lane_class": None, "exit": None, "wall_ms": None}
    expected = EXPECTED_FORMAL.get(cid, DEFAULT_EXPECTED_FORMAL)
    formal_class = formal.get("lane_class")
    # No-verdict formal outcomes (lane produced no JSON, errored on the
    # final file's shape, or timed out) are NOT_RUN-equivalent: the
    # verdict falls back to hidden green, labelled, per the documented
    # norm. Substantive classes (proved/refuted/unknown/vacuous/...)
    # still decide compatibility.
    formal["no_verdict"] = formal_class is None or formal_class in ("error_shape", "timeout")
    formal_compatible = None if formal["no_verdict"] else (formal_class in expected)
    hidden_green = hidden["status"] == "green"
    correct = bool(hidden_green and formal_compatible is not False)
    if not hidden_green:
        basis = "hidden_not_green"
    elif formal_compatible is None:
        basis = "hidden_green_formal_NOT_RUN"
    elif formal_compatible:
        basis = "hidden_green_and_formal_compatible"
    else:
        basis = "hidden_green_formal_incompatible"
    return {
        "hidden": hidden,
        "visible": visible,
        "formal": formal,
        "formal_expected_compatible": sorted(expected),
        "formal_compatible": formal_compatible,
        "correct": correct,
        "correct_basis": basis,
    }


def aggregate(runs):
    """Per-arm aggregates from run records. Dry-run and NOT_RUN records
    are counted separately and never enter the correct rates."""
    arms = {}
    for arm in ARMS:
        arm_runs = [r for r in runs if r.get("arm") == arm]
        executed = [r for r in arm_runs if r.get("status") in ("completed", "timeout", "error")]
        dry = [r for r in arm_runs if r.get("status") == "dry_run_no_model"]
        not_run = [r for r in arm_runs if r.get("status") == "not_run"]
        walls = [r["agent"]["wall_ms"] for r in executed if r.get("agent")]
        rounds = [r["agent"]["model_calls"] for r in executed
                  if r.get("agent") and r["agent"].get("model_calls") is not None]
        tool_calls = [r["agent"]["tool_calls"] for r in executed if r.get("agent")]

        def tok_sum(key, source):
            total = 0
            seen = False
            for r in executed:
                a = r.get("agent") or {}
                if a.get("tokens_source") == source and a.get("tokens"):
                    seen = True
                    total += int(a["tokens"].get(key) or 0)
            return total if seen else None

        correct = sum(1 for r in executed if (r.get("judge") or {}).get("correct"))
        arms[arm] = {
            "planned": len(arm_runs),
            "executed": len(executed),
            "dry_run_no_model": len(dry),
            "not_run": len(not_run),
            "not_run_causes": sorted({r.get("cause") for r in not_run if r.get("cause")}),
            "correct": correct,
            "correct_rate": (round(correct / len(executed), 4) if executed else None),
            "formal_not_run_executed": sum(
                1 for r in executed
                if (r.get("judge") or {}).get("formal_compatible") is None),
            "tokens_input_observed": tok_sum("input", "observed"),
            "tokens_output_observed": tok_sum("output", "observed"),
            "tokens_reasoning_observed": tok_sum("reasoning", "observed"),
            "tokens_cached_observed": tok_sum("cached", "observed"),
            "tokens_estimated_total": tok_sum("estimated_total", "estimated"),
            "model_calls_total": sum(rounds) if rounds else None,
            "tool_calls_total": sum(tool_calls) if tool_calls else None,
            "wall_ms_p50": pct(walls, 50),
            "wall_ms_p95": pct(walls, 95),
            "rounds_p50": pct(rounds, 50),
            "rounds_p95": pct(rounds, 95),
            "tool_calls_p50": pct(tool_calls, 50),
            "tool_calls_p95": pct(tool_calls, 95),
        }
    return arms


def _fmt(v):
    return "NOT_RUN" if v is None else str(v)


def render_markdown(receipt):
    dry = receipt.get("mode") == "dry_run_no_model"
    title = ("AFV-11 agent A/B - DRY-RUN sin modelo (copia+juez, sin agente)"
             if dry else "AFV-11 agent A/B (CGH-378)")
    lines = [
        f"## {title}",
        "",
        f"- corpus manifest sha256: `{receipt.get('corpus', {}).get('manifest_sha256_before')}` "
        f"(before ok={receipt.get('corpus', {}).get('manifest_ok_before')}, "
        f"after ok={receipt.get('corpus', {}).get('manifest_ok_after')})",
        f"- modelo: `{receipt.get('pinned', {}).get('model')}` esfuerzo `{receipt.get('pinned', {}).get('effort')}` "
        f"timeout/corrida `{receipt.get('pinned', {}).get('timeout_s')}s` reps `{receipt.get('pinned', {}).get('reps')}` "
        f"casos `{','.join(receipt.get('pinned', {}).get('cases') or [])}`",
        f"- presupuesto de corridas: {receipt.get('pinned', {}).get('budget_runs_planned')} "
        f"({len(receipt.get('pinned', {}).get('cases') or [])} casos x {len(receipt.get('pinned', {}).get('arms') or [])} brazos x reps)",
        "",
        "| brazo | corridas | correctas | tasa | tokens in (obs) | tokens out (obs) | model calls | tool calls | wall p50 ms | wall p95 ms | rondas p50 | rondas p95 |",
        "|---|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for arm in ARMS:
        if arm not in (receipt.get("pinned", {}).get("arms") or []):
            continue
        a = receipt["aggregate"][arm]
        if dry:
            lines.append(f"| {arm} | DRY-RUN x{a['planned']} | - | - | - | - | - | - | - | - | - | - |")
        elif a["executed"] == 0:
            cause = "; ".join(a["not_run_causes"]) or "sin corridas ejecutadas"
            lines.append(f"| {arm} | NOT_RUN x{a['not_run']} | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN | NOT_RUN |")
            lines.append("")
            lines.append(f"  - causa NOT_RUN ({arm}): {cause}")
        else:
            lines.append(
                f"| {arm} | {a['executed']} | {a['correct']} | {a['correct_rate']} "
                f"| {_fmt(a['tokens_input_observed'])} | {_fmt(a['tokens_output_observed'])} "
                f"| {_fmt(a['model_calls_total'])} | {_fmt(a['tool_calls_total'])} "
                f"| {_fmt(a['wall_ms_p50'])} | {_fmt(a['wall_ms_p95'])} "
                f"| {_fmt(a['rounds_p50'])} | {_fmt(a['rounds_p95'])} |")
            if a["formal_not_run_executed"]:
                lines.append("")
                lines.append(f"  - {arm}: {a['formal_not_run_executed']} corrida(s) con formal NOT_RUN "
                             "(veredicto = hidden verde, etiquetado en el receipt).")
            if a["tokens_estimated_total"] is not None:
                lines.append(f"  - {arm}: tokens estimados (sin usage observado) = {a['tokens_estimated_total']}.")
    lines += [
        "",
        "| caso | brazo | rep | estado | correcto | hidden | formal | cambiado | wall ms | rondas | tool calls |",
        "|---|---|---|---|---|---|---|---|---|---|---|",
    ]
    for r in receipt.get("runs", []):
        j = r.get("judge") or {}
        a = r.get("agent") or {}
        lines.append(
            f"| {r.get('case')} | {r.get('arm')} | {r.get('rep')} | {r.get('status')} "
            f"| {j.get('correct')} | {(j.get('hidden') or {}).get('status')} "
            f"| {(j.get('formal') or {}).get('lane_class') or 'NOT_RUN'} "
            f"| {r.get('changed')} | {_fmt(a.get('wall_ms'))} "
            f"| {_fmt(a.get('model_calls'))} | {_fmt(a.get('tool_calls'))} |")
    lines.append("")
    return "\n".join(lines)


def build_env(extra_lib_paths):
    env = dict(os.environ)
    paths = [p for p in (env.get("LD_LIBRARY_PATH", "").split(":") if env.get("LD_LIBRARY_PATH") else [])]
    for p in extra_lib_paths or []:
        if p and p not in paths:
            paths.insert(0, p)
    if paths:
        env["LD_LIBRARY_PATH"] = ":".join(paths)
    return env


def run_one(corpus_dir, case, arm, rep, cfg):
    corpus_dir = pathlib.Path(corpus_dir)
    cid = case["id"]
    run_key = f"{cid}__{arm}__rep{rep}"
    out_run = pathlib.Path(cfg["out_dir"]) / cid / arm / f"rep{rep}"
    out_run.mkdir(parents=True, exist_ok=True)
    wt = pathlib.Path(cfg["work_dir"]) / run_key / "wt"
    if wt.exists():
        shutil.rmtree(wt)
    wt.mkdir(parents=True)
    judge_dir = pathlib.Path(cfg["work_dir"]) / run_key / "judge"

    original_text = (corpus_dir / "cases" / cid / "candidate.rs").read_text()
    visible_text = (corpus_dir / "cases" / cid / "visible_tests.rs").read_text()
    (wt / "candidate.rs").write_text(original_text)
    (wt / "visible_tests.rs").write_text(visible_text)
    (wt / "strip_kani.py").write_text(STRIP_KANI_PY)
    (wt / "run_visible_tests.sh").write_text(RUN_VISIBLE_SH)
    (wt / "run_visible_tests.sh").chmod(0o755)

    cogni_bin = cfg.get("cogni_bin") or ""
    prompt = build_prompt(case, arm, cogni_bin, original_text)
    prompt_path = pathlib.Path(cfg["work_dir"]) / run_key / "prompt.txt"
    prompt_path.parent.mkdir(parents=True, exist_ok=True)
    prompt_path.write_text(prompt)
    (out_run / "prompt.txt").write_text(prompt)

    env = build_env(cfg.get("extra_lib_paths"))
    agent = {"exit": None, "wall_ms": None, "timed_out": False, "spawn_error": None,
             "model_resolved": None, "model_calls": None, "tool_calls": None,
             "tool_breakdown": {}, "tokens": None, "tokens_source": "none"}
    status = None
    cause = None
    transcript_text = ""
    if cfg.get("no_model"):
        status = "dry_run_no_model"
    elif arm == "producto" and not (cogni_bin and pathlib.Path(cogni_bin).is_file()):
        status = "not_run"
        cause = f"cogni_bin_missing:{cogni_bin or '<empty>'}"
    else:
        argv = [
            cfg["muse_bin"], "exec", "--json",
            "--workspace", str(wt),
            "--prompt-file", str(prompt_path),
            "--approval-mode", "never",
            "--disable-web-tools",
            "--disable-reminders",
            "--no-foreign-personal-context",
            "--no-session-log",
            "--model", cfg["model"],
            "--reasoning-effort", cfg["effort"],
            "--max-model-steps", str(cfg["max_model_steps"]),
        ]
        r = run_cmd(argv, cwd=wt, timeout=cfg["timeout_s"], env=env)
        transcript_text = r.get("stdout") or ""
        (out_run / "transcript.jsonl").write_text(transcript_text)
        (out_run / "stderr.txt").write_text(r.get("stderr") or "")
        parsed = parse_transcript(transcript_text, prompt)
        agent.update({
            "exit": r["exit"], "wall_ms": r["wall_ms"], "timed_out": r["timed_out"],
            "spawn_error": r.get("spawn_error"),
            "model_resolved": parsed["model_resolved"],
            "model_calls": parsed["model_calls"],
            "tool_calls": parsed["tool_calls"],
            "tool_breakdown": parsed["tool_breakdown"],
            "tokens": parsed["tokens"], "tokens_source": parsed["tokens_source"],
            "stderr_tail": (r.get("stderr") or "")[-1500:],
        })
        if r.get("spawn_error"):
            status, cause = "error", f"spawn_error:{r['spawn_error']}"
        elif r["timed_out"]:
            status = "timeout"
        elif r["exit"] != 0:
            status, cause = "error", f"agent_exit:{r['exit']}"
        else:
            status = "completed"

    final_path = wt / "candidate.rs"
    final_text = final_path.read_text() if final_path.is_file() else ""
    (out_run / "final-candidate.rs").write_text(final_text)
    judge = judge_case(corpus_dir, case, final_text, cogni_bin, judge_dir, env,
                       cfg["judge_timeout_s"])
    return {
        "case": cid, "arm": arm, "rep": rep, "status": status, "cause": cause,
        "agent": agent,
        "prompt_sha256": sha256_text(prompt),
        "final_candidate_sha256": sha256_text(final_text),
        "changed": final_text != original_text,
        "final_missing": not final_path.is_file(),
        "judge": judge,
        "transcript_path": str(out_run / "transcript.jsonl") if status not in ("dry_run_no_model", "not_run") else None,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--corpus-dir", required=True, help="sealed AFV-11 corpus dir (read-only)")
    ap.add_argument("--cogni-bin", default="", help="pinned cognicode CLI (producto arm + formal judge)")
    ap.add_argument("--out-dir", required=True, help="results dir (JSON+md+transcripts); outside git repos")
    ap.add_argument("--work-dir", required=True, help="temp worktrees root (under TMPDIR)")
    ap.add_argument("--cases", default="", help="comma-separated case ids (default: all corpus cases)")
    ap.add_argument("--arms", default="baseline,producto")
    ap.add_argument("--reps", type=int, default=2)
    ap.add_argument("--timeout-s", type=int, default=600, help="per-run agent timeout")
    ap.add_argument("--judge-timeout-s", type=int, default=180)
    ap.add_argument("--model", default="muse-ember-1.1")
    ap.add_argument("--effort", default="medium")
    ap.add_argument("--max-model-steps", type=int, default=30)
    ap.add_argument("--muse-bin", default="muse")
    ap.add_argument("--extra-lib-path", action="append", default=[], dest="extra_lib_paths",
                    help="extra LD_LIBRARY_PATH entry for the cogni binary (repeatable)")
    ap.add_argument("--no-model", action="store_true",
                    help="dry run: copy+judge only, no agent invocation, labelled everywhere")
    args = ap.parse_args(argv)

    corpus_dir = pathlib.Path(args.corpus_dir).resolve()
    out_dir = pathlib.Path(args.out_dir)
    work_dir = pathlib.Path(args.work_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    work_dir.mkdir(parents=True, exist_ok=True)
    corpus = json.loads((corpus_dir / "corpus.json").read_text())
    all_cases = corpus["cases"]
    wanted = [s.strip() for s in args.cases.split(",") if s.strip()] if args.cases else None
    cases = [c for c in all_cases if not wanted or c["id"] in wanted]
    unknown = sorted(set(wanted or []) - {c["id"] for c in all_cases})
    arms = [a.strip() for a in args.arms.split(",") if a.strip()]
    if unknown or not cases or any(a not in ARMS for a in arms) or args.reps < 1:
        print(f"error: unknown_cases={unknown} cases={len(cases)} arms={arms} reps={args.reps}", file=sys.stderr)
        return 2

    ok_before, manifest_sha, mismatches = verify_manifest(corpus_dir)
    started = datetime.now(timezone.utc).isoformat()
    receipt = {
        "schema": SCHEMA, "task": TASK,
        "mode": "dry_run_no_model" if args.no_model else "agent",
        "started_at": started, "finished_at": None,
        "corpus": {"dir": str(corpus_dir), "manifest_sha256_before": manifest_sha,
                   "manifest_ok_before": ok_before, "manifest_mismatches_before": mismatches,
                   "manifest_sha256_after": None, "manifest_ok_after": None,
                   "manifest_mismatches_after": None},
        "pinned": {
            "model": args.model, "effort": args.effort,
            "max_model_steps": args.max_model_steps, "timeout_s": args.timeout_s,
            "judge_timeout_s": args.judge_timeout_s, "reps": args.reps,
            "cases": [c["id"] for c in cases], "arms": arms,
            "budget_runs_planned": len(cases) * len(arms) * args.reps,
            "cogni_bin": args.cogni_bin or None,
            "cogni_bin_sha256": sha256_file(args.cogni_bin) if args.cogni_bin and pathlib.Path(args.cogni_bin).is_file() else None,
            "muse_bin": args.muse_bin,
            "extra_lib_paths": args.extra_lib_paths,
        },
        "runs": [], "aggregate": {},
        "status": "aborted_manifest_mismatch" if not ok_before else "running",
    }
    receipt_path = out_dir / "receipt.json"
    if not ok_before:
        receipt_path.write_text(json.dumps(receipt, indent=1, default=str))
        print(f"manifest mismatch before any run: {mismatches}", file=sys.stderr)
        return 2

    cfg = {"out_dir": str(out_dir), "work_dir": str(work_dir), "cogni_bin": args.cogni_bin,
           "muse_bin": args.muse_bin, "model": args.model, "effort": args.effort,
           "max_model_steps": args.max_model_steps, "timeout_s": args.timeout_s,
           "judge_timeout_s": args.judge_timeout_s, "no_model": args.no_model,
           "extra_lib_paths": args.extra_lib_paths}
    for case in cases:
        for arm in arms:
            for rep in range(1, args.reps + 1):
                rec = run_one(corpus_dir, case, arm, rep, cfg)
                receipt["runs"].append(rec)
                receipt["aggregate"] = aggregate(receipt["runs"])
                receipt_path.write_text(json.dumps(receipt, indent=1, default=str))
                print(f"{case['id']} {arm} rep{rep} -> {rec['status']} correct={rec['judge']['correct']}", flush=True)

    ok_after, manifest_sha_after, mismatches_after = verify_manifest(corpus_dir)
    receipt["corpus"].update({
        "manifest_sha256_after": manifest_sha_after, "manifest_ok_after": ok_after,
        "manifest_mismatches_after": mismatches_after})
    receipt["finished_at"] = datetime.now(timezone.utc).isoformat()
    receipt["aggregate"] = aggregate(receipt["runs"])
    executed_any = any(r["status"] in ("completed", "timeout", "error") for r in receipt["runs"])
    receipt["status"] = ("dry_run" if args.no_model else
                         "complete" if executed_any and ok_after else
                         "not_run" if not executed_any else "partial_or_manifest_problem")
    receipt_path.write_text(json.dumps(receipt, indent=1, default=str))
    (out_dir / "table.md").write_text(render_markdown(receipt) + "\n")
    print("wrote", receipt_path, "status", receipt["status"])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())




