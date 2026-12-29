# CIB-04 preregistration (CGH-349) — frozen before any pilot session

This document is the first commit of the CIB-04 pilot. Nothing in it may be
changed after pilot results are seen; corrections are new commits *after*
the results they correct, with the original preserved here.

The machine-readable twin is `cib04_preregistro.json` (same content,
generated from the public corpus prompts). If they ever disagree, this
markdown file governs and the disagreement is a defect to report.

## Base and corpus

- Branch `feat/cgh-349-cib04-pilot`, base
  `e688e748c67935b74382ef5fb220bfb2387859be` (CIB-01, CIB-02, CIB-05 included).
- Corpus: `cognicode-home/benchmarks/cib-corpus/` (CIB-03), read-only here.
  Seal status: **SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE** — usable as a
  pilot oracle, not as a signed confirmatory oracle. Declared in the
  analysis as well.
- `gold/` is touched only (a) by `scorer/score.py` at scoring time and
  (b) by a blind adjudicator mapping free-form answers to fact ids *after*
  answers are sealed (see Scoring protocol). Gold never enters an evaluated
  session. The runner corpus for CIB-04 therefore contains prompts only.

## Split decision — option (a): pilot split only, 32 runs

The task text describes 12×4×2 = 96 runs. That design would consume the
dev and holdout splits. I choose **(a) pilot only**:

- Questions: **CIB-Q05, CIB-Q06, CIB-Q07, CIB-Q08** (4).
- Arms A/B/C/D × replicas 2 = **32 sessions**.
- Dev (Q01–Q04): **not consumed**. Holdout (Q09–Q12): **not consumed** —
  it stays a holdout for a later confirmatory run (CIB-06).
- Justification: the corpus `split_rule` separates holdout by family and
  snapshot precisely to keep it untouched; burning it in the pilot would
  destroy that. 96 sessions also do not fit the 60-minute attempt budget.
  The deviation from 96 is declared here, before any session, as required.

Replica rule: replica 1 = `prompt_replicas[0]`, replica 2 =
`prompt_replicas[1]` from `corpus/questions.json`. The primary prompt
wording is reserved and not used in the pilot.

Questions (frozen; full texts in the JSON twin):

| id | difficulty | family | repo | pinned commit | tree given to the session |
|---|---|---|---|---|---|
| CIB-Q05 | medium | decision-contract | cognicode-guard | `c9499a33028ca5208d2825e1ed08f7043e17293e` | sibling `../cognicode-guard` (root) |
| CIB-Q06 | medium | decision-contract | cognicode-explorer | `9a9cdd6196b7e95dd384aca6397814a0afa3c703` | sibling `../cognicode-explorer` (root) |
| CIB-Q07 | hard | responsibility | CogniCode | `6c838c56ee587ff5d64b9d417859581da1694b62` | sibling `../CogniCode/crates/cognicode-core/src/application` |
| CIB-Q08 | hard | evidence-at-sha (negative design) | cognicode-guard | `c9499a33028ca5208d2825e1ed08f7043e17293e` | sibling `../cognicode-guard/crates/guard-domain` |

Sibling HEADs were verified equal to the pinned commits before writing
this. Pre-existing untracked files in the siblings (explorer:
`PROJECT.json`, `crates/cognicode-runtime/src/bin/`; CogniCode:
`PROJECT.json` at root, outside the Q07 tree) are declared residuals.

Subtree narrowing for Q07/Q08 follows each question's own scope ("core
services", "domain layer"); Q05/Q06 keep the repository root because the
route/diff they ask about spans the repo. The same tree is given to every
arm of a question.

## Arms (runner profiles A–D from CIB-02, reused unchanged)

- **A** shell only: `rg_search, git_grep, find_files, read_file`.
- **B** A + LSP: `lsp_definition, lsp_references`.
- **C** B + CogniCode: `smart_search, graph_search_idf, query_symbol_index,
  find_usages, get_symbol_code, codebase_map, pack`.
- **D** C + read-only Guard: `guard_next_actions, guard_capabilities,
  guard_doctor, guard_explain, guard_fix_preview, guard_rules_list`.
  Guard stratum: **published only**; local-optin is NOT_RUN, never merged
  (same contract as CIB-02).

Contrasts: **B−C** isolates the Core (CogniCode) benefit over LSP alone;
**A−C** (reported as C−A) confounds LSP with Core and must not be read as
a pure LSP or pure Core effect; **C−D** is the read-only Guard increment;
**D−A** is the full stack. B−A (LSP increment) is reported as auxiliary.

## Prompts (frozen)

Session system prompt for CIB-04 (verbatim; the CIB-01/02 sentence
"Answer in a few lines." is dropped because these are multi-part questions
scored on atomic claims — the only prompt deviation from CIB-02, declared
here rather than discovered later):

> You are an agent that answers questions about a codebase. You have tools
> over the project the session holds. Use them to find the truth on the
> ground before you answer. Name the symbols you answer with, and the file
> they are declared in. If the tools show that the project does not hold
> it, say that it does not hold it, and do not invent a symbol.

Session user message (template; `{replica_text}`, `{commit}`, `{repo}`
substituted per session):

```
{replica_text}

Answer from the tree you have access to, at the pinned commit {commit} of {repo}. Break the answer into short atomic claims, one fact per line prefixed with '- '. After each claim, cite evidence as path:startline-endline from the project root you were given that supports exactly that claim. Cover every part of the question. If the evidence does not answer a part, say so explicitly for that part instead of guessing.
```

## Model, budget, order

- Model: runtime default of the machine (no `--model` override; same
  selection rule as CIB-02). At preregistration the default resolves to
  DeepSeek-Flash with a configured endpoint/token; the receipt manifest
  records the model actually used.
- Binaries (same as CIB-02): published `cognicode-mcp` 0.109.0,
  pinned-toolchain `rust-analyzer`, published `cognicode-guard-mcp`.
- Budget per session, equal for every arm: `max_calls=12`,
  `max_tokens=1500` per model call, `model_timeout=120s`,
  `shell_timeout=30s`, `lsp_wait=60s` (runner semantics).
- Order: `seed=349`, `random.Random(349).shuffle` over the 32 sessions
  (8 prompt-cases × 4 arms × 1 rep via the CIB-02 plan); the execution
  order is recorded in the receipt manifest.
- Attempt budget: 60 minutes wall for the pilot execution. The receipt is
  written incrementally per session; anything unfinished at the budget is
  `NOT_RUN` with cause. Failures are never deleted; prompts/thresholds
  never change after results.

## Scoring protocol (blind, sealed before unmasking)

1. Run the 32 sessions → `cib04_receipt.json` (incremental per session).
2. **Seal answers**: commit the receipt. No gold is read before this.
3. Build a masked copy (random ids, arm/session labels removed; shuffle
   seed kept private in the worktree). A blind adjudicator maps each
   free-form answer to corpus fact ids (required / acceptable alternative /
   distractor / unsupported) plus evidence `{fact_id, commit}` per
   `rubric/rubric.md`, blind to arm. Gold descriptions are exposed only to
   that adjudicator, only after step 2, and only mapped ids come back.
4. Run `scorer/score.py` (the only scorer-side gold consumer) on the
   masked answers; commit masked scores + sha256 of the mapping file.
   That commit seals the scores **before** unmasking.
5. Unmask in the analysis commit: join masked ids to arms, compute the
   metrics below.

Scorer `tokens` field per answer: provider `input_tokens + output_tokens`
(cache tokens are reported separately, never merged into billing or into
this field). USD cost is NOT_RUN: the receipt carries no pricing and none
is invented.

## Metrics (frozen definitions)

Per answer: scorer precision/recall/F1/evidence density/labels; null
denominators stay null (never zero).

- Macro precision/recall/F1 per arm, overall and by difficulty (pilot has
  no easy question: easy is NOT_RUN coverage here), with null-exclusion
  counts.
- Verified facts per 1000 tokens: `sum(correct) / sum(input+output) × 1000`
  per arm; cache-inclusive variant as sensitivity.
- Time to first evidence: `elapsed_ms` of the first trace entry with
  outcome `supported`; null when there is none.
- Time to accepted answer: `wall_ms` over accepted sessions, p50/p95.
  **Accepted** := precision ≥ 0.5 ∧ recall ≥ 0.5 ∧ no `contradicted` label.
- Latency p50/p95 of `wall_ms` (linear interpolation) per arm over
  executed sessions (`status != NOT_RUN`).
- Cost per accepted task: total tokens / accepted count and total wall /
  accepted count per arm (null when accepted count is 0).
- Intervals: cluster bootstrap by question (4 clusters, 2000 resamples,
  seed 349, percentile 2.5/97.5) for each macro-F1 contrast, plus the
  question-level paired diffs. With 4 questions these intervals are
  descriptive only; no generalisation is claimed.
- Coverage/effects: sessions by status per arm; `invoked_tools` union and
  LSP/Guard invocation rates; trace outcome rates
  (supported/unsupported/unknown); failures retained verbatim; per-family
  and negative-design (Q08) behaviour from scorer labels.

Contrasts estimated: A−C, B−C, C−D (and D−C), D−A, plus auxiliary B−A.
Signs are reported exactly as computed; the Core benefit is B−C only.

## Decision rule (frozen now)

Let `best` = the better of C/D by macro F1.

- **GO** (invest in the confirmatory run): `best.F1 − A.F1 ≥ 0.15` ∧
  `best.median_tokens ≤ 1.30 × A.median_tokens` ∧
  `best.accepted_rate ≥ A.accepted_rate`.
- **NO-GO**: `best.F1 − A.F1 ≤ 0.00` ∧ `best.median_tokens ≥ A.median_tokens`
  ∧ `best.median_wall ≥ A.median_wall`.
- **ITERATE**: everything else — including a positive gain below 0.15,
  equal quality with a ≥30% token/wall saving (the 30% objectives), or
  LSP/Guard effectively never invoked so the hypothesis went untested.

The decision is recorded with its numbers even when there is no
improvement. This pilot decides *investment*; it does not prove effects.

## Power and cost for the confirmatory run (frozen method)

Paired question-level F1 diffs (`best − A`, 4 pilot questions, sd ddof=1):
`n_req = ceil(((1.96+0.84) × sd_diff / 0.15)²)` questions for
α=0.05 two-sided, power 0.80, δ=0.15. Confirmatory sessions =
`n_req × 4 arms × 2 replicas`; token cost = pilot mean tokens/session ×
sessions. The sd from 4 diffs is disclosed; if `n_req` exceeds what the
12-question corpus can supply, that is declared (confirmatory then needs
new questions, not just the holdout).

## Known residuals declared before running

- The model may never invoke LSP/Guard (CIB-02 residual). `invoked_tools`
  per session is the evidence; offered ≠ invoked.
- SEALED_UNSIGNED corpus: pilot oracle only.
- No easy question in the pilot split; Go coverage is dev-only and not
  consumed here.
- Sibling untracked files (above) sit inside two trees.
- 4 questions / 2 families groups cannot support generalisation.
