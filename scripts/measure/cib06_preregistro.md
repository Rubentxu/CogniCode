# CIB-06 preregistration v2 (CGH-351) — frozen before any new session

This document is the first commit of CIB-06. Nothing in it may change after
results are seen; corrections are new commits *after* the results they
correct, with this file preserved. The machine-readable twin is
`cib06_preregistro.json` (same frozen content; `cib06_corpus.json` is
generated from the public corpus prompts). If md and json ever disagree,
this markdown governs and the disagreement is a defect to report.

## Why this task does not scale automatically

CGH-351 says "after a favourable decision". The CIB-04 decision was
**ITERATE** (`cib04_analysis.md`): 22/32 primary sessions ended
`budget_exhausted`, 21/32 final answers are empty, and every scorer F1 is
null because no session produced a claim-bearing answer. So CIB-06 first
validates the corrected design in a smoke gate on the dev split (Fase A).
The confirmatory run (Fase B) executes only if the preregistered gate
passes *and* an authorized envelope covers it (AC1). If the gate fails, the
correct deliverable is the documented inconclusive (AC5), not 576 blind
sessions.

## Base and corpus

- Branch `feat/cgh-351-cib06-confirmatory`, base
  `e8c5d93ade2e5b579cf7e7b2eb5838524418e5f7` (includes CIB-01/02/04/05 and
  AFV). Verified: worktree HEAD equals the base at preregistration.
- Corpus: `cognicode-home/benchmarks/cib-corpus/` (CIB-03), read-only here.
  Seal status: **SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE** — usable as a
  pilot/gate oracle, not as a signed confirmatory oracle. Declared again in
  every analysis this task writes.
- Splits at preregistration: **pilot consumed** by CIB-04 (never reused for
  claims here); **dev intact** (Q01–Q04, used by the Fase A gate);
  **holdout intact** (Q09–Q12, reserved for Fase B).
- `gold/` is touched only (a) by `scorer/score.py` at scoring time and
  (b) by the blind adjudicator mapping free-form answers to fact ids
  *after* answers are sealed (see Scoring protocol). Gold never enters an
  evaluated session. Runner corpora here contain prompts only.

Sibling HEADs verified equal to the pinned commits before writing this:
CogniCode `6c838c56…`, cognicode-guard `c9499a33…`, cognicode-explorer
`9a9cdd61…`. Pre-existing untracked files in siblings (CogniCode:
`PROJECT.json`; explorer: `PROJECT.json`,
`crates/cognicode-runtime/src/bin/`) are declared residuals, as in CIB-04.

## AC2 arithmetic resolved: what "holdout 48×4×3=576" can mean

The sealed corpus holds **4 holdout questions** (Q09–Q12), 4 dev, 4 pilot —
12 total, each with 2 prompt replicas. Against that real corpus:

- 576 at 4 arms × 3 repetitions would require **48 questions**. The corpus
  has 4 holdout questions. Even dev+holdout together are 8 questions.
- No factorisation of 576 fits the sealed corpus: 4 holdout questions ×
  2 replicas × 4 arms × 3 reps = **96 sessions** is the largest
  confirmatory design the untouched holdout supports without inventing
  questions, replicas or repetitions beyond the frozen corpus/protocol.
  (8 prompt-cases × 4 arms × 3 reps = 96.)
- Dev cannot top up the confirmatory count: Fase A consumes dev for the
  gate, so dev answers are not confirmatory evidence afterwards.

**Resolution declared here, before any session:** 576 is **not executable**
on the sealed corpus. Reaching it would require a new corpus of ≥48
questions with its own seal and human signatures — out of scope for
CGH-351, and not invented silently here. The preregistered confirmatory
design (Fase B, only if the gate passes and the envelope is authorized) is
the maximum the sealed holdout supports: **96 sessions** (below), with its
power calculation. Any larger run needs corpus work this task does not do.

## Corrected design (what changes vs CIB-04, and why)

CIB-04 trace facts (primary attempt, 32 sessions, verified from
`cib04_receipt.json` at preregistration):

- All 22 `budget_exhausted` sessions stopped at exactly the cap
  (`model_calls = 12`); the 10 completed used 7–12 model turns.
- Tool calls per session: median 24, range 12–43 — the *model-turn* cap,
  not the tool-call count, was binding.
- 21/32 final answers empty; the 2 non-empty completed finals are
  claim-free preambles (≤115 chars). Evidence existed in traces
  (734 supported trace outcomes in attempt 2) but never became an answer.
- Median provider usage per session: 36,894 input+output tokens
  (cache-read reported separately, median 203,968), median wall ≈37 s.

Corrections frozen now (both apply to every CIB-06 session):

1. **Exploration budget doubled: `max_calls = 24` model turns** (was 12).
   Justification: every exhausted session was still emitting tool calls at
   the cap, i.e. the cap cut exploration mid-flight, not at natural
   completion. 24 is the double the brief anticipated; token/wall cost is
   projected in the envelope below and measured per session.
2. **Forced final round in the runner (`run_case(..., forced_final=True)`)**:
   if the exploration loop ends by budget exhaustion, the runner appends
   one final user message (verbatim below), calls the model once more with
   **no tools**, and takes its text as the session answer. Exactly one
   forced call, counted in provider usage and in the envelope. If the
   forced call errors, times out or returns no text, the previous answer
   text (possibly empty) is kept and the failure is recorded in the
   receipt (`forced_final.outcome`). Status stays `budget_exhausted` —
   the exploration budget did exhaust; `forced_final` + `answer` carry
   what the final round produced. Sessions that answer before the cap
   never see the forced round. Timeout/model-error stops never trigger
   it. Declared confound: budget doubling and forced final are introduced
   together (as one corrected design); this task does not isolate which
   of the two fixes carries any improvement.

Forced-final user message (verbatim):

> You must now answer. The tool budget is over: no more tools are available. Write the final answer now, from the evidence you already gathered: short atomic claims, one fact per line prefixed with '- ', each followed by its evidence citation as path:startline-endline. Cover every part of the question; where the evidence does not answer a part, say so explicitly for that part instead of guessing. Do not call tools and do not add preamble.

Everything else stays as CIB-04: same system prompt, same user-message
template, same arms A–D from CIB-02, same timeouts
(`model_timeout=120s`, `shell_timeout=30s`, `lsp_wait=60s`), same model
selection rule (runtime default; receipt records the model actually used),
same binaries (published `cognicode-mcp` 0.109.0, pinned `rust-analyzer`,
published `cognicode-guard-mcp`; Guard stratum published only, local-optin
NOT_RUN, never merged).

Prompts (frozen, identical to CIB-04): system prompt `CIB04_SYSTEM` and the
atomic-claims user template in `cib04_preregistro.json` are reused
byte-for-byte. Replica rule: replica 1 = `prompt_replicas[0]`, replica 2 =
`prompt_replicas[1]`; the primary prompt wording stays reserved (unused in
Fase A and in the preregistered Fase B count above).

Per-call output cap: `max_tokens=1500` for Fase A/B calls (exploration and
forced final alike), unchanged from CIB-04.

## AC3 smoke resolved: exact factorisation of 16

AC3 asks to repeat "smoke CIB-01 2×2×2×2" on the new version with the same
receipt format. The executed history: CIB-01 receipt = 2 cases × arms
{A,C} × 1 rep = 4 runs; CIB-02 smoke = 2 cases × profiles {A,B,C,D} ×
2 reps = 16 runs on the same CIB-01 corpus (`cib02_corpus.json`), receipt
kind `cib02-smoke-receipt`, seed 347, budget `max_calls=8`.

**Resolution declared here:** the 16 is executed as the CIB-02 factorial
**2 questions × 4 profiles × 2 repetitions = 16**, where the profile factor
4 is the task text's "2×2" read arithmetically. No additional independent
binary factors exist in the CIB-01/02 design to fill a literal 2×2×2×2:
arms A/B/C have no Guard stratum, and a second seed cohort would only
re-shuffle execution order, not add a treatment factor. Inventing such
dimensions to match notation would fake a design; the honest repeat is
the CIB-02 plan byte-identical (same corpus file, same seed-347 order,
same receipt format/kind), run on the corrected runner with
`--forced-final` and the CIB-01/02 exploration budget (`max_calls=8`,
+1 forced call max → ≤9 model calls/session). Output:
`cib06_smoke_receipt.json`. Any session the envelope does not reach is
NOT_RUN with cause, never silently dropped (the manifest records the full
plan before execution).

## Fase A (gate): dev smoke with the corrected design

- Questions: **CIB-Q01–Q04** (dev split, first use). Prompt-cases:
  4 questions × 2 replicas = 8 (`cib06_corpus.json`, prompts only).
- Arms: A and C are the priority shard (16 sessions). B and D (16 more)
  run **only if the gate passes** (they are dev smoke too, never
  confirmatory evidence) and the envelope below allows them.
- Order: `seed=351`, `random.Random(351).shuffle` via the CIB-02 plan
  within each shard; execution order recorded in each receipt manifest.
- Trees (same tree for every arm of a question; pinned commits above):
  Q01 `../../CogniCode` (root — handler-to-service path spans the repo),
  Q02 `../../cognicode-guard` (root), Q03 `../../cognicode-explorer`
  (root), Q04 `../../CogniCode/sandbox/fixtures/go-hello` (the fixture the
  question scopes).

### Gate (frozen numbers; evaluated after blind scoring of the A/C shard)

- *Executed* session: status `completed` or `budget_exhausted` (a forced
  final answer counts; the session ran to a model answer or an exhausted
  exploration+final round). `NOT_RUN`/`session_error` sessions are
  excluded from denominators and reported.
- *Claim-bearing*: the blind adjudication attributes ≥1 atomic claim to
  the answer (any mapped fact label). The pre-scoring proxy (≥1 line
  starting with `- `) is reported but never gates.
- **G1**: claim-bearing fraction among executed A/C dev sessions ≥ 0.50
  overall, **and** ≥ 0.40 within arm A, **and** ≥ 0.40 within arm C
  (with 8 executed/arm at most: at least 4/8 per arm, 8/16 overall).
- **G2**: macro F1 non-null for arm A and for arm C (scorer definitions as
  in CIB-04; null = no answer with a precision denominator).
- **PASS := G1 ∧ G2.** CIB-04 scored 0/32 claim-bearing and F1 null in
  every arm, so 0.50/0.40 is a viability bar for the corrected design,
  not a quality claim. **FAIL (either clause) → no Fase B**: the
  deliverable is preregistration + sealed receipts + recomputed
  power/cost + the documented inconclusive (AC5). Gate numbers are
  computed from sealed masked scores before unmasking arm labels beyond
  the A/C shard definition already frozen here.

## Fase B (only if the gate passes): preregistered confirmatory

- Holdout only: **Q09–Q12**, 8 prompt-cases (2 replicas each) × arms
  A/B/C/D × 3 reps = **96 sessions**, seed 351 order, same prompts,
  budgets and forced-final rule as Fase A. Never dev or pilot for
  confirmatory claims.
- Trees: Q09 explorer root @`9a9cdd61…`; Q11 explorer root @`9a9cdd61…`
  (later snapshot; the earlier `d564e25b…` is in that repo's history);
  Q12 CogniCode root @`6c838c56…` (history back to `e87a8fa6…` present);
  Q10 CogniCode @`e87a8fa6…` requires a tree materialised at that older
  commit (sibling HEAD is `6c838c56…`): Fase B must create that checkout
  before running and the receipt records `revision_match` per session;
  if it cannot be materialised, Q10 sessions are NOT_RUN with cause,
  declared — never silently repointed at the newer tree.
- Scoring: blind chain identical to CIB-04 (receipt sealed → masked
  answers → adjudication → scorer → masked scores sealed → unmask).
  Gold only via scorer/adjudicator after sealing.
- **Envelope:** Fase B is **not authorized by this attempt's envelope**
  (below). If the gate passes, Fase B sessions are NOT_RUN
  (suspended AC1) in the report until the supervisor authorizes the
  ampliación (96 sessions ≤ 2,400 model calls at ≤25/session). No Fase B
  session runs inside CGH-351's attempt budget.

## Envelope AU-351 (AC1, frozen numbers)

Authorized for this attempt (sessions × model calls, the AC1 unit):

| phase | sessions | model calls/session | subtotal cap |
|---|---|---|---|
| AC3 smoke repeat | ≤16 | ≤9 (8 + forced) | ≤144 |
| Fase A shard A/C | ≤16 | ≤25 (24 + forced) | ≤400 |
| Fase A shard B/D (gate-pass only) | ≤16 | ≤25 | ≤400 |
| **Attempt total** | **≤48** | — | **≤944** |

Token projection (labelled projection, not measurement): CIB-04 measured
median 36,894 input+output tokens/session at ≤12 turns; Fase A at
≤24+1 turns projects ≈2× exploration tokens ≈ 70k/session × 32 ≈
2.3M input+output tokens (cache-read separate, measured per session).
USD cost stays NOT_RUN (no pricing in receipts; none invented).

Suspension rule: before each session the runner-side accounting checks
the caps above (planned sessions already recorded in the manifest). When
the next session would exceed a cap — or the 60-minute attempt wall
budget from the journal expires — execution of that phase **suspends by
resource**: the partial receipt is sealed as-is, unexecuted planned
sessions are declared NOT_RUN with the suspension cause in the analysis,
and no further session starts without an ampliación. Nothing is cut
silently; receipts are rewritten incrementally per session (runner
behaviour inherited from CIB-04) so a suspension keeps every record
produced. Invalid attempts are kept sealed, never deleted (CIB-04
precedent).

## Scoring protocol (blind, sealed before unmasking — as CIB-04)

1. Run sessions → receipt(s) written incrementally (`--out`).
2. **Seal answers**: commit the receipt. No gold read before this.
3. Masked copy (random ids, arm/session labels removed; private mapping
   held outside the repo by the worker). Blind adjudicator maps each
   answer to corpus fact ids + evidence per `rubric/rubric.md`, blind to
   arm. Gold descriptions exposed only to the adjudicator, only now.
4. `scorer/score.py` on masked answers; commit masked scores + sha256 of
   the mapping/scorer files — scores sealed **before** unmasking.
5. Unmask in the analysis commit (`cib06_analysis.py` → `cib06_analysis.md`):
   gate evaluation, metrics, power/cost, decision.

## Metrics, power and cost (frozen definitions; AC2/AC4)

Per-answer scorer fields as in CIB-04 (precision/recall/F1/evidence
density/labels; null denominators stay null). Frozen reports per phase:
macro P/R/F1 per arm (overall + difficulty), verified facts per 1,000
tokens (input+output; cache-inclusive as sensitivity), time-to-first
evidence (trace `elapsed_ms`), time-to-accepted-answer (accepted :=
P≥0.5 ∧ R≥0.5 ∧ no `contradicted`), latency p50/p95 of `wall_ms`,
sessions by status, `invoked_tools` rates (LSP/Core/Guard effectively
invoked — offered ≠ invoked), per-family behaviour, negative-design
behaviour from scorer labels.

Contrasts: B−C isolates the Core benefit; A−C confounds LSP+Core;
C−D is the read-only Guard increment; D−A full stack; B−A auxiliary LSP.
Intervals: cluster bootstrap by question (2000 resamples, seed 351,
percentile 2.5/97.5) — descriptive at 4 clusters, no generalisation.

Power (frozen method, as CIB-04, recomputed on Fase A): paired
question-level F1 diffs C−A over estimable dev questions (sd ddof=1;
questions with a null arm diff excluded and counted):
`n_req = ceil(((1.96+0.84) × sd_diff / 0.15)²)` questions for α=0.05
two-sided, power 0.80, δ=0.15 (sd=0 ⇒ formula degenerate: `n_req`
reported as the 4-question corpus floor with the degeneracy declared).
Detectable δ at the holdout's 4 questions: `δ_min = 2.80 × sd_diff / 2`.
If `n_req > 4`, the sealed holdout cannot power δ=0.15 — declared
verdict, feeding AC5; Fase B at 96 sessions would still be reported as
underpowered/descriptive, never as confirmatory proof.

Cost (AC4; measurement vs estimation labelled everywhere):
sessions×model-calls (measured, incl. forced-final calls); provider
tokens measured as supplied (input/output/cache/reasoning separate;
absent fields declared absent, never estimated as billing); tool bytes
and tool estimated-tokens (labelled estimation, first-entry method as in
CIB-04); wall/model/tool/setup ms (setup for arms C/D includes index
warmup — the indexing cost line, measured as `session_setup_ms` sums);
cost per accepted task = total tokens ÷ accepted count and total wall ÷
accepted count per arm (null at 0 accepted); human review = adjudicated
answers count + mapping effort declared NOT_RUN-measured (no instrument;
never presented as zero); sensitivity: cache-inclusive token totals
alongside the headline input+output figures.

## Decision outcomes (frozen)

- **Gate FAIL** → INCONCLUISO (AC5): corrected design not viable at this
  budget/model on dev; no Fase B; power/cost recomputed from sealed data;
  scaling requires a new decision, never automatic.
- **Gate PASS** → Fase A B/D shard if envelope allows; Fase B remains
  NOT_RUN(AC1) pending supervisor envelope ampliación, with power/cost
  for the 96-session confirmatory attached. READY_FOR_REVIEW is not
  acceptance; the supervisor owns the scaling decision.

## Known residuals declared before running

- Corpus SEALED_UNSIGNED: gate/pilot-grade oracle, not a signed
  confirmatory oracle; human blind signatures still pending (manifest).
- The model may still never invoke LSP/Guard (CIB-02/CIB-04 residual:
  LSP in 0/8 B and 1/16 C/D sessions; Guard in 0/8 D). `invoked_tools`
  is the evidence.
- Budget-doubling and forced-final effects are confounded by design
  (above).
- Dev has no hard question (2 easy, 2 medium); holdout skews hard
  (3 hard, 1 medium). Difficulty coverage is split-bound.
- Q10's pinned tree differs from the sibling HEAD (materialisation duty
  in Fase B, above).
- Sibling untracked files (above) sit inside two trees given to sessions.
- 4-question clusters cannot support generalisation claims.
