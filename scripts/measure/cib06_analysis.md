# CIB-06 analysis (CGH-351) — Fase A gate on the dev split

**Decision: INCONCLUISO (AC5)** — gate FAIL (G1=FAIL: claim-bearing 4/16 = 0.25, A rate 0.38, C rate 0.12; G2=pass: macro F1 A=0.806, C=0.600). The corrected design is not viable at this budget/model on dev; no Fase B runs and nothing scales automatically.

Preregistration: `cib06_preregistro.md` (first commit, frozen before any session). Corpus seal: **SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE** (gate oracle, not a signed confirmatory oracle). Scores were sealed masked before this unmasking analysis; gold was consumed only by `scorer/score.py` and the post-seal blind adjudicator.

## Sessions by status and forced final

Statuses (all shards in this analysis): {'completed': 12, 'budget_exhausted': 4}.
Forced-final outcomes: {'not_invoked': 12, 'empty': 4}.

## Macro quality per arm (scorer, sealed before unmasking)

| arm | planned | executed | claim-bearing | P | R | F1 | accepted | median in+out tok | wall p50/p95 ms | verified/1000 tok | cost/accepted tok |
|---|---|---|---|---|---|---|---|---|---|---|---|
| A | 8 | 8 | 3/8 | 0.700 (n=3) | 0.375 (n=8) | 0.806 (n=3) | 3 | 49596 | 59158/123039 | 0.022 | 153171 |
| C | 8 | 8 | 1/8 | 0.429 (n=1) | 0.125 (n=8) | 0.600 (n=1) | 0 | 68409 | 70479/200575 | 0.006 | null |

## Contrast C-A (cluster bootstrap by question, descriptive)

95% CI: [-0.108, -0.108] over 2000 resamples (4 question clusters; no generalisation claimed). B-C isolates the Core benefit where B/D shards exist; A-C confounds LSP with Core.

## Power for the confirmatory run (frozen method)

| question | F1 C | F1 A | diff C-A |
|---|---|---|---|
| CIB-Q01 | null | null | null (excluded) |
| CIB-Q02 | null | 1.000 | null (excluded) |
| CIB-Q03 | null | null | null (excluded) |
| CIB-Q04 | 0.600 | 0.708 | -0.108 |

Estimable paired diffs: 1 (<2) — sd and n_req are NOT_RUN (not estimable). The sealed holdout (4 questions) cannot be sized from this gate.

## Coverage: what was actually invoked

- LSP: A: 0/8, C: 1/8
- Core: A: 0/8, C: 5/8
- Guard: A: 0/8, C: 0/8

## Cost (AC4): measurement vs estimation

Provider tokens are measured as supplied (input+output headline; cache-read separate). Tool estimated-tokens are estimation (bytes-based, labelled). Setup ms for C/D includes index warmup (the indexing line). USD: NOT_RUN (no pricing in receipts). Human review: adjudicated answers counted below; measured effort NOT_RUN (no instrument — never presented as zero).

| shard | sessions recorded | model calls (measured) | tool calls | provider in+out tok (measured) | cache-read tok (measured) | tool est. tok | setup ms (indexing) | wall ms |
|---|---|---|---|---|---|---|---|---|
| Fase A A/C | 16 | 256 | 547 | 962258 | 8263808 | 4886242 (estimation) | 66729 | 1255390 |
| AC3 smoke | 16 | 90 | 112 | 157565 | 552192 | 1991853 (estimation) | 14035 | 203244 |

Adjudicated (human-review proxy count): 16 scored answers; adjudication effort measured: NOT_RUN.

## Execution incidents and NOT_RUN declaration

- Shard attempt 0 (03:46:43–03:48:28) aborted on a runner defect
  (`KeyError: 'cib04'` in the evaluation block, fixed in `eb02404e`
  before any scoring). No receipt was written; at most one session's
  model calls (≤25) were spent unrecorded. The sealed receipt is the
  rerun (`b778c83f`); prompts, arms, budget and seed were unchanged.
- Forced final in this shard: 4/4 budget-exhausted sessions returned
  `empty` (the forced tools-free call produced no text; prior preamble
  kept). In the AC3 smoke the single forced call answered. With this
  model/provider the forced round is unreliable — mechanism NOT_RUN as a
  dependable fix (inferred cause: reasoning-only replies consuming the
  call; the receipt records only that no text block came back).
- Empty answers dominate: 7 completed sessions never emitted text and
  4 exhausted sessions kept only a preamble — 11/16 executed sessions
  have no answer text. By question, claim-bearing answers: Q01 0/4,
  Q02 1/4 (the F1=1.000 arm-A session), Q03 0/4, Q04 3/4.
- The C−A bootstrap CI is degenerate (one estimable question diff);
  it is reported by the frozen method and carries no information.
- **NOT_RUN**: Fase A B/D shard (16 sessions) — gate failed, so the
  conditional shard does not run. Confirmatory Fase B (96 sessions,
  holdout): NOT_RUN — gate fail and AC1 envelope never authorized.
  No further session ran after the gate evaluation in this task.

## Limits (declared, not generalised)

- Dev gate: 4 questions (2 easy, 2 medium, 0 hard), 2 replicas each; holdout skews hard. Cluster intervals rest on 4 clusters.
- Corpus SEALED_UNSIGNED: gate-grade oracle pending human signatures.
- Budget-doubling and forced-final effects are confounded by design; `forced_final.outcome` per session is the mechanism evidence.
- Offered tools are not invoked tools; LSP/Core/Guard rates above are from `invoked_tools` traces.

