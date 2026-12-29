"""CIB-04 analysis (CGH-349): metrics, contrasts and decision, after unmasking.

This script runs only after the blind scores are sealed (see
cib04_preregistro.md, scoring protocol steps 4-5). Inputs: the merged
receipt (attempt 1 invalidated + attempt 2 primary), the sealed masked
scores, and the private mask mapping. It never reads gold: every quality
number comes from the corpus scorer output sealed before unmasking.

All definitions are the ones frozen in cib04_preregistro.json before any
session: macro means over non-null scorer values, verified facts per 1000
(input+output) tokens, time-to-first-supported-evidence from trace
elapsed_ms, accepted := P>=0.5 and R>=0.5 and no contradicted label,
cluster bootstrap by question (seed 349), and the GO/ITERATE/NO-GO rule.
"""

from __future__ import annotations

import argparse
import json
import math
import random
import statistics
from collections import Counter, defaultdict
from pathlib import Path


def mean_or_none(values):
    present = [v for v in values if v is not None]
    return (sum(present) / len(present) if present else None, len(present))


def percentile(values, q):
    """Linear-interpolation percentile (numpy 'linear' method)."""
    ordered = sorted(values)
    if not ordered:
        return None
    if len(ordered) == 1:
        return ordered[0]
    rank = q * (len(ordered) - 1)
    low = math.floor(rank)
    high = math.ceil(rank)
    if low == high:
        return ordered[int(rank)]
    frac = rank - low
    return ordered[low] * (1 - frac) + ordered[high] * frac


def fmt(value, nd=3):
    return "null" if value is None else f"{value:.{nd}f}"


def tokens_of(run, include_cache=False):
    usage = run.get("provider_usage") or {}
    total = (usage.get("input_tokens") or 0) + (usage.get("output_tokens") or 0)
    if include_cache:
        total += (usage.get("cache_read_input_tokens") or 0)
        total += (usage.get("cache_creation_input_tokens") or 0)
    return total


def first_evidence_ms(run):
    for entry in run.get("trace") or []:
        if entry.get("outcome") == "supported" and entry.get("elapsed_ms") is not None:
            return entry["elapsed_ms"]
    return None


def macro(rows, field):
    value, counted = mean_or_none([row[field] for row in rows])
    return value, counted, len(rows) - counted


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--receipt", required=True, help="merged cib04_receipt.json")
    parser.add_argument("--scores", required=True, help="sealed masked scores JSON")
    parser.add_argument("--mapping", required=True, help="private mask mapping JSON")
    parser.add_argument("--out", required=True, help="cib04_analysis.md to write")
    args = parser.parse_args(argv)

    receipt = json.loads(Path(args.receipt).read_text(encoding="utf-8"))
    sealed = json.loads(Path(args.scores).read_text(encoding="utf-8"))
    mapping = json.loads(Path(args.mapping).read_text(encoding="utf-8"))
    scores_by_masked = sealed["scores_by_masked_id"]

    primary = [r for r in receipt["runs"] if r.get("primary")]
    attempt1 = [r for r in receipt["runs"] if not r.get("primary")]
    by_session = {r["session_id"]: r for r in primary}

    # Join sealed (masked) scores to sessions/arms: this is the unmasking.
    joined = []
    for masked_id, score in sorted(scores_by_masked.items()):
        info = mapping[masked_id]
        run = by_session[info["session_id"]]
        assert run["arm"] == info["arm"] and run["question_id"] == info["question_id"]
        accepted = (
            score["precision"] is not None and score["precision"] >= 0.5
            and score["recall"] is not None and score["recall"] >= 0.5
            and "contradicted" not in score["labels"]
        )
        joined.append({
            "masked_id": masked_id, "run": run, "score": score,
            "arm": run["arm"], "question_id": run["question_id"],
            "difficulty": run["difficulty"], "family": run["family"],
            "accepted": accepted,
            "tokens": tokens_of(run),
            "tokens_cache": tokens_of(run, include_cache=True),
            "wall_ms": run.get("wall_ms") or 0.0,
            "first_evidence_ms": first_evidence_ms(run),
        })

    arms = ["A", "B", "C", "D"]
    by_arm = {a: [j for j in joined if j["arm"] == a] for a in arms}
    questions = sorted({j["question_id"] for j in joined})

    def arm_macro(rows):
        return {f: macro([j["score"] for j in rows], f)
                for f in ("precision", "recall", "f1", "evidence_density")}

    # --- cluster bootstrap by question for macro-F1 contrasts -------------
    def question_macro_f1(arm, chosen_questions):
        values = []
        for qid in chosen_questions:
            for j in by_arm[arm]:
                if j["question_id"] == qid and j["score"]["f1"] is not None:
                    values.append(j["score"]["f1"])
        return sum(values) / len(values) if values else None

    rng = random.Random(349)
    contrasts = [("C-A", "C", "A"), ("C-B", "C", "B"), ("D-C", "D", "C"),
                 ("D-A", "D", "A"), ("B-A", "B", "A")]
    boot = {name: [] for name, _, _ in contrasts}
    for _ in range(2000):
        drawn = [rng.choice(questions) for _ in questions]
        macros = {a: question_macro_f1(a, drawn) for a in arms}
        for name, hi, lo in contrasts:
            if macros[hi] is not None and macros[lo] is not None:
                boot[name].append(macros[hi] - macros[lo])

    # --- decision rule (frozen) -------------------------------------------
    macros_f1 = {a: arm_macro(by_arm[a])["f1"][0] for a in arms}
    med_tokens = {a: statistics.median([j["tokens"] for j in by_arm[a]]) for a in arms}
    med_wall = {a: statistics.median([j["wall_ms"] for j in by_arm[a]]) for a in arms}
    acc_rate = {a: (sum(1 for j in by_arm[a] if j["accepted"]) / len(by_arm[a])
                    if by_arm[a] else None) for a in arms}
    best = max(("C", "D"), key=lambda a: (macros_f1[a] is not None, macros_f1[a] or -1))
    if macros_f1["A"] is None or macros_f1[best] is None:
        decision = "ITERATE"
        decision_why = ("macro F1 is null for A or for the best enhanced arm "
                        "(no non-null answers), so the GO/NO-GO quality "
                        "conditions cannot be met; the hypothesis is untested "
                        "at this budget, which the frozen rule counts as ITERATE")
    else:
        delta = macros_f1[best] - macros_f1["A"]
        if delta >= 0.15 and med_tokens[best] <= 1.30 * med_tokens["A"] \
                and acc_rate[best] >= acc_rate["A"]:
            decision = "GO"
            decision_why = (f"{best}-A macro F1 delta {delta:.3f} >= 0.15, "
                            f"median tokens {med_tokens[best]:.0f} <= 1.30 x A "
                            f"({med_tokens['A']:.0f}), accepted rate "
                            f"{acc_rate[best]:.2f} >= A ({acc_rate['A']:.2f})")
        elif delta <= 0.00 and med_tokens[best] >= med_tokens["A"] \
                and med_wall[best] >= med_wall["A"]:
            decision = "NO-GO"
            decision_why = (f"{best}-A macro F1 delta {delta:.3f} <= 0, median "
                            f"tokens {med_tokens[best]:.0f} >= A ({med_tokens['A']:.0f}) "
                            f"and median wall {med_wall[best]:.0f} ms >= A ({med_wall['A']:.0f}) ms")
        else:
            decision = "ITERATE"
            decision_why = (f"neither GO nor NO-GO condition holds: {best}-A macro "
                            f"F1 delta {delta:.3f}, median tokens {med_tokens[best]:.0f} "
                            f"vs A {med_tokens['A']:.0f}, median wall "
                            f"{med_wall[best]:.0f} vs A {med_wall['A']:.0f} ms, "
                            f"accepted {acc_rate[best]:.2f} vs A {acc_rate['A']:.2f}")

    # --- power / confirmatory cost (frozen method) -------------------------
    def question_level_f1(arm, qid):
        value, _, _ = macro([j["score"] for j in by_arm[arm]
                             if j["question_id"] == qid], "f1")
        return value

    diffs = []
    for qid in questions:
        hi, lo = question_level_f1(best, qid), question_level_f1("A", qid)
        if hi is not None and lo is not None:
            diffs.append(hi - lo)
    power_lines = []
    if len(diffs) >= 2:
        sd = statistics.stdev(diffs)
        if sd == 0:
            power_lines.append(f"paired question F1 diffs ({best}-A) = "
                               f"{[round(d, 3) for d in diffs]}; sd_diff = 0, "
                               "so the normal-approximation size is not estimable")
        else:
            n_req = math.ceil(((1.96 + 0.84) * sd / 0.15) ** 2)
            all_tokens = [j["tokens"] for j in joined]
            mean_tokens = sum(all_tokens) / len(all_tokens)
            sessions_req = n_req * 4 * 2
            power_lines.append(
                f"paired question F1 diffs ({best}-A) = {[round(d, 3) for d in diffs]}; "
                f"sd_diff = {sd:.3f} (ddof=1, n={len(diffs)} questions); "
                f"n_req = ceil(((1.96+0.84)*{sd:.3f}/0.15)^2) = {n_req} questions; "
                f"confirmatory sessions = {n_req} x 4 arms x 2 replicas = {sessions_req}; "
                f"mean tokens/session (primary) = {mean_tokens:.0f}; "
                f"estimated confirmatory token cost = {mean_tokens * sessions_req:.0f} tokens")
            if n_req > 12:
                power_lines.append(
                    "n_req exceeds the 12-question CIB-03 corpus: a confirmatory "
                    "run needs new questions/snapshots, not only the holdout.")
    else:
        power_lines.append(
            f"paired question F1 diffs ({best}-A) estimable for {len(diffs)} "
            "question(s) only (the rest are null); sd and n_req are not "
            "estimable from the pilot. A confirmatory size cannot be derived "
            "until answers exist at a budget where F1 is defined.")

    # --- assemble markdown --------------------------------------------------
    lines = []
    lines.append("# CIB-04 analysis (CGH-349) — pilot on the CIB-03 pilot split")
    lines.append("")
    lines.append(f"**Decision: {decision}** — {decision_why}.")
    lines.append("")
    lines.append("Corpus seal: **SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE** "
                 "(pilot oracle, not a signed confirmatory oracle). "
                 "Preregistration: `cib04_preregistro.md` (first commit "
                 "`3f6e2d7f`), frozen before any session. Scores were sealed "
                 "masked (`cib04_scores_sealed.json` commit) before this "
                 "unmasking analysis.")
    lines.append("")
    lines.append("## Attempts and validity")
    lines.append("")
    a1_outcomes = Counter(t["outcome"] for r in attempt1 for t in r.get("trace") or [])
    lines.append(f"- Attempt 1 (32 sessions, sealed in `6148ea8d`): INVALID. Corpus "
                 f"tree paths resolved to nonexistent directories; trace outcomes "
                 f"{dict(a1_outcomes)} (0 supported), C/D MCP sessions died at "
                 f"startup. No gold read, no score computed. Retained in the "
                 f"receipt with `primary=false`.")
    lines.append(f"- Attempt 2 (32 sessions, `primary=true`): the analysed pilot. "
                 f"Tree paths fixed to `../../<sibling>` (`cd54d66d`); prompts, arms, "
                 f"budget, seed `349` and thresholds unchanged from the preregistration.")
    lines.append(f"- Sessions by status (attempt 2): "
                 f"{dict(Counter(r['status'] for r in primary))}. "
                 f"NOT_RUN/session_error: "
                 f"{sum(1 for r in primary if r['status'] not in ('completed','budget_exhausted'))}. "
                 f"Empty final answers: {sum(1 for r in primary if not (r['answer'] or '').strip())} of {len(primary)}.")
    lines.append("")
    lines.append("## Macro quality per arm (scorer, sealed before unmasking)")
    lines.append("")
    lines.append("| arm | n | P | R | F1 | evid. density | P null | R null | F1 null | accepted |")
    lines.append("|---|---|---|---|---|---|---|---|---|---|")
    for a in arms:
        m = arm_macro(by_arm[a])
        lines.append(
            f"| {a} | {len(by_arm[a])} | {fmt(m['precision'][0])} | {fmt(m['recall'][0])} | "
            f"{fmt(m['f1'][0])} | {fmt(m['evidence_density'][0])} | {m['precision'][2]} | "
            f"{m['recall'][2]} | {m['f1'][2]} | {acc_rate[a]:.2f} |")
    lines.append("")
    lines.append("By difficulty (pilot has no easy question; easy = NOT_RUN coverage):")
    lines.append("")
    lines.append("| difficulty | arm | F1 | n(F1) |")
    lines.append("|---|---|---|---|")
    for diff in sorted({j["difficulty"] for j in joined}):
        for a in arms:
            rows = [j for j in by_arm[a] if j["difficulty"] == diff]
            f1, counted, _ = macro([j["score"] for j in rows], "f1")
            lines.append(f"| {diff} | {a} | {fmt(f1)} | {counted}/{len(rows)} |")
    lines.append("")
    lines.append("Per question (attempt 2; F1 is null for every question because no "
                 "session produced a claim-bearing final answer):")
    lines.append("")
    lines.append("| question | family | difficulty | statuses | nonempty final answers |")
    lines.append("|---|---|---|---|---|")
    for qid in questions:
        qrows = [r for r in primary if r["question_id"] == qid]
        fam = qrows[0]["family"]
        diff = qrows[0]["difficulty"]
        stats = dict(Counter(r["status"] for r in qrows))
        nonempty = sum(1 for r in qrows if (r["answer"] or "").strip())
        lines.append(f"| {qid} | {fam} | {diff} | {stats} | {nonempty}/{len(qrows)} |")
    lines.append("")
    lines.append("## Contrasts (macro F1 differences, cluster bootstrap by question)")
    lines.append("")
    lines.append("| contrast | delta (hi-lo) | 95% cluster-bootstrap CI | resamples |")
    lines.append("|---|---|---|---|")
    for name, hi, lo in contrasts:
        point = None
        if macros_f1[hi] is not None and macros_f1[lo] is not None:
            point = macros_f1[hi] - macros_f1[lo]
        draws = boot[name]
        ci = (f"[{fmt(percentile(draws, 0.025))}, {fmt(percentile(draws, 0.975))}]"
              if draws else "null")
        lines.append(f"| {name} | {fmt(point)} | {ci} | {len(draws)} |")
    lines.append("")
    lines.append("Brief naming: A-C = -(C-A), B-C = -(C-B), C-D = -(D-C), D-A as above. "
                 "Only C-B isolates the CogniCode Core benefit over LSP; C-A "
                 "confounds LSP with Core.")
    lines.append("")
    lines.append("## Cost, time and verified facts")
    lines.append("")
    lines.append("| arm | median tokens (in+out) | median wall ms | wall p50 | wall p95 | "
                 "verified/1000 tok | verified/1000 tok (cache-incl) | median first-evidence ms | "
                 "cost per accepted (tok) |")
    lines.append("|---|---|---|---|---|---|---|---|---|")
    for a in arms:
        rows = by_arm[a]
        correct = sum(j["score"]["correct"] for j in rows)
        tok = sum(j["tokens"] for j in rows)
        tok_c = sum(j["tokens_cache"] for j in rows)
        walls = [j["wall_ms"] for j in rows]
        firsts = [j["first_evidence_ms"] for j in rows if j["first_evidence_ms"] is not None]
        n_acc = sum(1 for j in rows if j["accepted"])
        lines.append(
            f"| {a} | {med_tokens[a]:.0f} | {med_wall[a]:.0f} | {fmt(percentile(walls, 0.5), 0)} | "
            f"{fmt(percentile(walls, 0.95), 0)} | {fmt(correct / tok * 1000 if tok else None, 3)} | "
            f"{fmt(correct / tok_c * 1000 if tok_c else None, 3)} | "
            f"{fmt(statistics.median(firsts) if firsts else None, 0)} "
            f"(n={len(firsts)}/{len(rows)}) | "
            f"{fmt(tok / n_acc if n_acc else None, 0)} (accepted={n_acc}) |")
    lines.append("")
    lines.append("USD cost: NOT_RUN (the receipt carries no pricing; none is estimated). "
                 "Cache tokens are reported only in the cache-inclusive sensitivity column; "
                 "the decision rule uses input+output tokens.")
    lines.append("")
    lines.append("## Coverage: what was actually invoked")
    lines.append("")
    lines.append("| arm | sessions invoking LSP | sessions invoking CogniCore retrieval | "
                 "sessions invoking Guard (D) | trace supported/unsupported/unknown |")
    lines.append("|---|---|---|---|---|")
    for a in arms:
        rows = by_arm[a]
        lsp_sessions = sum(1 for j in rows if {"lsp_definition", "lsp_references"}
                           & set(j["run"].get("invoked_tools") or []))
        cogni_names = {"smart_search", "graph_search_idf", "query_symbol_index",
                       "find_usages", "get_symbol_code", "codebase_map", "pack"}
        cogni_sessions = sum(1 for j in rows if cogni_names
                             & set(j["run"].get("invoked_tools") or []))
        guard_sessions = sum(1 for j in rows if any(t.startswith("guard_")
                             for t in (j["run"].get("invoked_tools") or [])))
        outcomes = Counter(t["outcome"] for j in rows for t in j["run"].get("trace") or [])
        lines.append(f"| {a} | {lsp_sessions}/{len(rows)} | {cogni_sessions}/{len(rows)} | "
                     f"{guard_sessions}/{len(rows)} | "
                     f"{outcomes.get('supported', 0)}/{outcomes.get('unsupported', 0)}/{outcomes.get('unknown', 0)} |")
    lines.append("")
    lines.append("## Power and cost for a confirmatory run (frozen method)")
    lines.append("")
    for line in power_lines:
        lines.append(f"- {line}")
    lines.append("")
    lines.append("## Limits (declared, not generalised)")
    lines.append("")
    lines.append("- 4 pilot questions (2 medium, 2 hard, 0 easy), 2 replicas each: "
                 "cluster intervals rest on 4 clusters and are descriptive only.")
    completed = [r for r in primary if r["status"] == "completed"]
    max_final_chars = max((len(r["answer"] or "") for r in primary), default=0)
    lines.append(f"- Attempt 2: 22/32 sessions ended `budget_exhausted` under the "
                 f"preregistered 12-call budget and 21/32 final answers are empty; "
                 f"even the {len(completed)} `completed` sessions' final texts are at "
                 f"most {max_final_chars} chars and claim-free (blind adjudication: "
                 f"preamble sentences only), so every scorer F1 is null by the frozen "
                 f"rules. Nothing was deleted or re-scored after unmasking.")
    lines.append("- LSP was invoked in 0/8 B sessions and 1/16 C/D sessions combined; "
                 "Guard tools in 0/8 D sessions: the LSP and Guard hypotheses were "
                 "effectively untested under this model/prompt/budget, independent "
                 "of the empty-answer failure.")
    lines.append("- Corpus is SEALED_UNSIGNED: pilot-grade oracle pending two human "
                 "blind signatures and adjudicator sign-off.")
    lines.append("- Holdout (Q09-Q12) and dev (Q01-Q04) were not consumed; a "
                 "confirmatory run still has an untouched holdout.")
    lines.append("")

    Path(args.out).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"decision={decision}")
    print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
