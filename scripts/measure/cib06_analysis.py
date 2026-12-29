"""CIB-06 analysis (CGH-351): Fase A gate, metrics, power and cost.

Runs only after blind scores are sealed (cib06_preregistro.md, scoring
protocol). Inputs: the Fase A receipt(s), the sealed masked scores and the
private mask mapping (held outside the repo). Quality numbers come from
the corpus scorer output sealed before unmasking; this script never
reads gold. Gate, power and cost definitions are the ones frozen in
cib06_preregistro.json before any session.
"""

from __future__ import annotations

import argparse
import json
import math
import random
import statistics
from collections import Counter
from pathlib import Path

CORE_TOOLS = {"smart_search", "graph_search_idf", "query_symbol_index",
              "find_usages", "get_symbol_code", "codebase_map", "pack"}
LSP_TOOLS = {"lsp_definition", "lsp_references"}
GUARD_TOOLS = {"guard_next_actions", "guard_capabilities", "guard_doctor",
               "guard_explain", "guard_fix_preview", "guard_rules_list"}


def fmt(value, nd=3):
    return "null" if value is None else f"{value:.{nd}f}"


def mean_or_none(values):
    present = [v for v in values if v is not None]
    return (sum(present) / len(present) if present else None, len(present))


def percentile(values, q):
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


def executed(run):
    return run.get("status") in ("completed", "budget_exhausted")


def load_shard(receipt_path, scores_path, mapping_path):
    """Join receipt runs to sealed scores via the private mapping."""
    receipt = json.loads(Path(receipt_path).read_text(encoding="utf-8"))
    scores = json.loads(Path(scores_path).read_text(encoding="utf-8"))["scores_by_masked_id"]
    mapping = json.loads(Path(mapping_path).read_text(encoding="utf-8"))
    by_session = {}
    for masked_id, entry in mapping.items():
        by_session[entry["session_id"]] = {
            "masked_id": masked_id,
            "claims": entry.get("claims", 0),
            "score": scores.get(masked_id),
        }
    rows = []
    for run in receipt["runs"]:
        row = dict(run)
        joined = by_session.get(run.get("session_id"), {})
        row["claims_adjudicated"] = joined.get("claims", 0)
        row["score"] = joined.get("score")
        rows.append(row)
    return receipt, rows


def arm_table(rows, arms):
    lines = []
    for arm in arms:
        arm_rows = [r for r in rows if r["arm"] == arm]
        ex = [r for r in arm_rows if executed(r)]
        scored = [r for r in ex if r.get("score")]
        prec, n_p = mean_or_none([(r["score"] or {}).get("precision") for r in scored])
        rec, n_r = mean_or_none([(r["score"] or {}).get("recall") for r in scored])
        f1, n_f1 = mean_or_none([(r["score"] or {}).get("f1") for r in scored])
        accepted = sum(1 for r in scored
                       if (r["score"].get("precision") or 0) >= 0.5
                       and (r["score"].get("recall") or 0) >= 0.5
                       and "contradicted" not in (r["score"].get("labels") or []))
        claims = sum(1 for r in ex if r.get("claims_adjudicated", 0) >= 1)
        walls = [r["phases"]["wall_ms"] for r in ex]
        toks = [tokens_of(r) for r in ex]
        correct = sum((r["score"] or {}).get("correct", 0) for r in scored)
        tok_sum = sum(toks) or 1
        fe = [v for v in (first_evidence_ms(r) for r in ex) if v is not None]
        lines.append({
            "arm": arm, "planned": len(arm_rows), "executed": len(ex),
            "claims": claims, "precision": prec, "n_p": n_p,
            "recall": rec, "n_r": n_r, "f1": f1, "n_f1": n_f1,
            "accepted": accepted,
            "acc_rate": accepted / len(ex) if ex else None,
            "claims_rate": claims / len(ex) if ex else None,
            "median_tokens": statistics.median(toks) if toks else None,
            "wall_p50": percentile(walls, 0.5), "wall_p95": percentile(walls, 0.95),
            "verified_1000": correct / tok_sum * 1000,
            "median_first_evidence": statistics.median(fe) if fe else None,
            "cost_per_accepted_tok": (sum(toks) / accepted) if accepted else None,
        })
    return lines


def question_arm_f1(rows, arm, question_id):
    vals = [(r["score"] or {}).get("f1") for r in rows
            if r["arm"] == arm and r.get("question_id") == question_id
            and executed(r) and r.get("score")]
    value, _ = mean_or_none(vals)
    return value


def cluster_ci(rows, hi, lo, seed=351, resamples=2000):
    questions = sorted({r.get("question_id") for r in rows if r.get("question_id")})
    diffs_by_q = []
    for q in questions:
        a = question_arm_f1(rows, hi, q)
        b = question_arm_f1(rows, lo, q)
        if a is not None and b is not None:
            diffs_by_q.append(a - b)
    if not diffs_by_q:
        return None, None, 0, diffs_by_q
    rng = random.Random(seed)
    boots = []
    for _ in range(resamples):
        sample = [rng.choice(diffs_by_q) for _ in diffs_by_q]
        boots.append(sum(sample) / len(sample))
    return percentile(boots, 0.025), percentile(boots, 0.975), resamples, diffs_by_q


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--receipt", required=True, help="AC shard receipt JSON")
    parser.add_argument("--scores", required=True, help="sealed masked scores JSON (AC)")
    parser.add_argument("--mapping", required=True, help="private mask mapping JSON (AC)")
    parser.add_argument("--receipt-bd", help="optional B/D shard receipt JSON")
    parser.add_argument("--scores-bd", help="optional sealed masked scores JSON (B/D)")
    parser.add_argument("--mapping-bd", help="optional private mask mapping JSON (B/D)")
    parser.add_argument("--smoke", help="optional AC3 smoke receipt JSON")
    parser.add_argument("--out", required=True, help="cib06_analysis.md to write")
    args = parser.parse_args(argv)

    receipt, rows = load_shard(args.receipt, args.scores, args.mapping)
    bd_rows = []
    if args.receipt_bd and args.scores_bd and args.mapping_bd:
        _, bd_rows = load_shard(args.receipt_bd, args.scores_bd, args.mapping_bd)
    all_rows = rows + bd_rows
    arms_present = [a for a in ("A", "B", "C", "D")
                    if any(r["arm"] == a for r in all_rows)]
    table = {line["arm"]: line for line in arm_table(all_rows, arms_present)}
    ac = {a: table.get(a) for a in ("A", "C")}

    # Gate on the A/C shard (frozen in cib06_preregistro.json).
    ex_ac = [r for r in rows if executed(r)]
    claims_ac = sum(1 for r in ex_ac if r.get("claims_adjudicated", 0) >= 1)
    frac = claims_ac / len(ex_ac) if ex_ac else None
    g1 = bool(frac is not None and frac >= 0.50
              and ac["A"] and (ac["A"]["claims_rate"] or 0) >= 0.40
              and ac["C"] and (ac["C"]["claims_rate"] or 0) >= 0.40)
    g2 = bool(ac["A"] and ac["A"]["f1"] is not None
              and ac["C"] and ac["C"]["f1"] is not None)
    gate_pass = g1 and g2

    # Power from paired question-level C-A diffs on the AC shard.
    questions = sorted({r.get("question_id") for r in rows if r.get("question_id")})
    diffs, diff_lines = [], []
    for q in questions:
        c_f1 = question_arm_f1(rows, "C", q)
        a_f1 = question_arm_f1(rows, "A", q)
        if c_f1 is not None and a_f1 is not None:
            diffs.append(c_f1 - a_f1)
            diff_lines.append(f"| {q} | {fmt(c_f1)} | {fmt(a_f1)} | {fmt(c_f1 - a_f1)} |")
        else:
            diff_lines.append(f"| {q} | {fmt(c_f1)} | {fmt(a_f1)} | null (excluded) |")
    if len(diffs) >= 2:
        sd = statistics.stdev(diffs)
        n_req = 4 if sd == 0 else math.ceil(((1.96 + 0.84) * sd / 0.15) ** 2)
        delta_min_4 = 2.80 * sd / 2
    else:
        sd, n_req, delta_min_4 = None, None, None
    ci_lo, ci_hi, n_boot, _ = cluster_ci(rows, "C", "A")

    statuses = Counter(r["status"] for r in all_rows)
    forced = Counter((r.get("forced_final") or {}).get("outcome", "absent")
                     for r in all_rows)
    invoked = {
        "LSP": {a: sum(1 for r in all_rows if r["arm"] == a
                       and LSP_TOOLS & set(r.get("invoked_tools") or []))
                for a in arms_present},
        "Core": {a: sum(1 for r in all_rows if r["arm"] == a
                        and CORE_TOOLS & set(r.get("invoked_tools") or []))
                 for a in arms_present},
        "Guard": {a: sum(1 for r in all_rows if r["arm"] == a
                         and GUARD_TOOLS & set(r.get("invoked_tools") or []))
                  for a in arms_present},
    }

    def cost_block(label, shard_rows):
        ex = [r for r in shard_rows if executed(r)]
        model_calls = sum((r.get("provider_usage") or {}).get("model_calls", 0)
                          for r in shard_rows)
        tool_calls = sum(r.get("tool_io", {}).get("calls", 0) for r in shard_rows)
        tok_in = sum((r.get("provider_usage") or {}).get("input_tokens", 0) for r in shard_rows)
        tok_out = sum((r.get("provider_usage") or {}).get("output_tokens", 0) for r in shard_rows)
        tok_cache = sum((r.get("provider_usage") or {}).get("cache_read_input_tokens", 0)
                        for r in shard_rows)
        est = sum(r.get("tool_io", {}).get("estimated_tokens", 0) for r in shard_rows)
        setup = sum(r.get("phases", {}).get("session_setup_ms", 0) for r in ex)
        wall = sum(r.get("wall_ms", 0) for r in ex)
        return (f"| {label} | {len(shard_rows)} | {model_calls} | {tool_calls} | "
                f"{tok_in + tok_out} | {tok_cache} | {est} (estimation) | {setup:.0f} | {wall:.0f} |")

    smoke_rows = []
    if args.smoke:
        smoke_rows = json.loads(Path(args.smoke).read_text(encoding="utf-8"))["runs"]

    out = []
    out.append("# CIB-06 analysis (CGH-351) — Fase A gate on the dev split")
    out.append("")
    if gate_pass:
        out.append(f"**Decision: GATE PASS** (G1 claim-bearing {claims_ac}/{len(ex_ac)}"
                   f" = {fmt(frac, 2)} overall; G2 macro F1 defined for A and C). "
                   "Confirmatory Fase B is NOT_RUN in this attempt (AC1 envelope not "
                   "authorized); scaling requires the supervisor's ampliacion.")
    else:
        out.append(f"**Decision: INCONCLUISO (AC5)** — gate FAIL (G1="
                   f"{'pass' if g1 else 'FAIL'}: claim-bearing {claims_ac}/{len(ex_ac)}"
                   f" = {fmt(frac, 2)}"
                   f", A rate {fmt(ac['A']['claims_rate'] if ac['A'] else None, 2)}"
                   f", C rate {fmt(ac['C']['claims_rate'] if ac['C'] else None, 2)}; "
                   f"G2={'pass' if g2 else 'FAIL'}: macro F1 A={fmt(ac['A']['f1'] if ac['A'] else None)}"
                   f", C={fmt(ac['C']['f1'] if ac['C'] else None)}). "
                   "The corrected design is not viable at this budget/model on dev; "
                   "no Fase B runs and nothing scales automatically.")
    out.append("")
    out.append("Preregistration: `cib06_preregistro.md` (first commit, frozen before "
               "any session). Corpus seal: **SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE** "
               "(gate oracle, not a signed confirmatory oracle). Scores were sealed "
               "masked before this unmasking analysis; gold was consumed only by "
               "`scorer/score.py` and the post-seal blind adjudicator.")
    out.append("")
    out.append("## Sessions by status and forced final")
    out.append("")
    out.append(f"Statuses (all shards in this analysis): {dict(statuses)}.")
    out.append(f"Forced-final outcomes: {dict(forced)}.")
    out.append("")
    out.append("## Macro quality per arm (scorer, sealed before unmasking)")
    out.append("")
    out.append("| arm | planned | executed | claim-bearing | P | R | F1 | accepted | median in+out tok | wall p50/p95 ms | verified/1000 tok | cost/accepted tok |")
    out.append("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for arm in arms_present:
        t = table[arm]
        out.append(
            f"| {arm} | {t['planned']} | {t['executed']} | {t['claims']}/{t['executed']} "
            f"| {fmt(t['precision'])} (n={t['n_p']}) | {fmt(t['recall'])} (n={t['n_r']}) "
            f"| {fmt(t['f1'])} (n={t['n_f1']}) | {t['accepted']} "
            f"| {fmt(t['median_tokens'], 0)} | {fmt(t['wall_p50'], 0)}/{fmt(t['wall_p95'], 0)} "
            f"| {fmt(t['verified_1000'])} | {fmt(t['cost_per_accepted_tok'], 0)} |")
    out.append("")
    out.append("## Contrast C-A (cluster bootstrap by question, descriptive)")
    out.append("")
    out.append(f"95% CI: [{fmt(ci_lo)}, {fmt(ci_hi)}] over {n_boot} resamples "
               "(4 question clusters; no generalisation claimed). "
               "B-C isolates the Core benefit where B/D shards exist; "
               "A-C confounds LSP with Core.")
    out.append("")
    out.append("## Power for the confirmatory run (frozen method)")
    out.append("")
    out.append("| question | F1 C | F1 A | diff C-A |")
    out.append("|---|---|---|---|")
    out.extend(diff_lines)
    out.append("")
    if sd is None:
        out.append(f"Estimable paired diffs: {len(diffs)} (<2) — sd and n_req are "
                   "NOT_RUN (not estimable). The sealed holdout (4 questions) "
                   "cannot be sized from this gate.")
    else:
        powered = "n_req <= 4: the 4-question holdout can reach the frozen size."
        if n_req > 4:
            powered = ("n_req > 4: the sealed holdout CANNOT power delta=0.15 at "
                       "80%; a 96-session confirmatory would be descriptive, "
                       "not confirmatory proof (AC5 evidence).")
        out.append(f"sd_diff (ddof=1) = {fmt(sd)} over {len(diffs)} estimable "
                   f"diffs; n_req = ceil((2.80*sd/0.15)^2) = {n_req} questions; "
                   f"detectable delta at n=4 = {fmt(delta_min_4)}. {powered}"
                   + (" (sd=0 degeneracy: 4-question floor applied.)" if sd == 0 else ""))
    out.append("")
    out.append("## Coverage: what was actually invoked")
    out.append("")
    for name, per_arm in invoked.items():
        counts = ", ".join(f"{a}: {per_arm[a]}/{table[a]['planned']}" for a in arms_present)
        out.append(f"- {name}: {counts}")
    out.append("")
    out.append("## Cost (AC4): measurement vs estimation")
    out.append("")
    out.append("Provider tokens are measured as supplied (input+output headline; "
               "cache-read separate). Tool estimated-tokens are estimation "
               "(bytes-based, labelled). Setup ms for C/D includes index warmup "
               "(the indexing line). USD: NOT_RUN (no pricing in receipts). "
               "Human review: adjudicated answers counted below; measured effort "
               "NOT_RUN (no instrument — never presented as zero).")
    out.append("")
    out.append("| shard | sessions recorded | model calls (measured) | tool calls | provider in+out tok (measured) | cache-read tok (measured) | tool est. tok | setup ms (indexing) | wall ms |")
    out.append("|---|---|---|---|---|---|---|---|---|")
    out.append(cost_block("Fase A A/C", rows))
    if bd_rows:
        out.append(cost_block("Fase A B/D", bd_rows))
    if smoke_rows:
        out.append(cost_block("AC3 smoke", smoke_rows))
    out.append("")
    out.append(f"Adjudicated (human-review proxy count): "
               f"{sum(1 for r in all_rows if r.get('score'))} scored answers; "
               "adjudication effort measured: NOT_RUN.")
    out.append("")
    out.append("## Limits (declared, not generalised)")
    out.append("")
    out.append("- Dev gate: 4 questions (2 easy, 2 medium, 0 hard), 2 replicas each; "
               "holdout skews hard. Cluster intervals rest on 4 clusters.")
    out.append("- Corpus SEALED_UNSIGNED: gate-grade oracle pending human signatures.")
    out.append("- Budget-doubling and forced-final effects are confounded by design; "
               "`forced_final.outcome` per session is the mechanism evidence.")
    out.append("- Offered tools are not invoked tools; LSP/Core/Guard rates above "
               "are from `invoked_tools` traces.")
    out.append("")
    Path(args.out).write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"gate_pass={gate_pass} G1={g1} G2={g2} claims={claims_ac}/{len(ex_ac)} "
          f"n_req={n_req} wrote {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
