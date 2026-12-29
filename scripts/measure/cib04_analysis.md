# CIB-04 analysis (CGH-349) — pilot on the CIB-03 pilot split

**Decision: ITERATE** — macro F1 is null for A or for the best enhanced arm (no non-null answers), so the GO/NO-GO quality conditions cannot be met; the hypothesis is untested at this budget, which the frozen rule counts as ITERATE.

Corpus seal: **SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE** (pilot oracle, not a signed confirmatory oracle). Preregistration: `cib04_preregistro.md` (first commit `3f6e2d7f`), frozen before any session. Scores were sealed masked (`cib04_scores_sealed.json` commit) before this unmasking analysis.

## Attempts and validity

- Attempt 1 (32 sessions, sealed in `6148ea8d`): INVALID. Corpus tree paths resolved to nonexistent directories; trace outcomes {'unknown': 225} (0 supported), C/D MCP sessions died at startup. No gold read, no score computed. Retained in the receipt with `primary=false`.
- Attempt 2 (32 sessions, `primary=true`): the analysed pilot. Tree paths fixed to `../../<sibling>` (`cd54d66d`); prompts, arms, budget, seed `349` and thresholds unchanged from the preregistration.
- Sessions by status (attempt 2): {'budget_exhausted': 22, 'completed': 10}. NOT_RUN/session_error: 0. Empty final answers: 21 of 32.

## Macro quality per arm (scorer, sealed before unmasking)

| arm | n | P | R | F1 | evid. density | P null | R null | F1 null | accepted |
|---|---|---|---|---|---|---|---|---|---|
| A | 8 | null | 0.000 | null | null | 8 | 0 | 8 | 0.00 |
| B | 8 | null | 0.000 | null | null | 8 | 0 | 8 | 0.00 |
| C | 8 | null | 0.000 | null | null | 8 | 0 | 8 | 0.00 |
| D | 8 | null | 0.000 | null | null | 8 | 0 | 8 | 0.00 |

By difficulty (pilot has no easy question; easy = NOT_RUN coverage):

| difficulty | arm | F1 | n(F1) |
|---|---|---|---|
| hard | A | null | 0/4 |
| hard | B | null | 0/4 |
| hard | C | null | 0/4 |
| hard | D | null | 0/4 |
| medium | A | null | 0/4 |
| medium | B | null | 0/4 |
| medium | C | null | 0/4 |
| medium | D | null | 0/4 |

Per question (attempt 2; F1 is null for every question because no session produced a claim-bearing final answer):

| question | family | difficulty | statuses | nonempty final answers |
|---|---|---|---|---|
| CIB-Q05 | decision-contract | medium | {'budget_exhausted': 6, 'completed': 2} | 4/8 |
| CIB-Q06 | decision-contract | medium | {'completed': 5, 'budget_exhausted': 3} | 3/8 |
| CIB-Q07 | responsibility | hard | {'budget_exhausted': 7, 'completed': 1} | 2/8 |
| CIB-Q08 | evidence-at-sha | hard | {'budget_exhausted': 6, 'completed': 2} | 2/8 |

## Contrasts (macro F1 differences, cluster bootstrap by question)

| contrast | delta (hi-lo) | 95% cluster-bootstrap CI | resamples |
|---|---|---|---|
| C-A | null | null | 0 |
| C-B | null | null | 0 |
| D-C | null | null | 0 |
| D-A | null | null | 0 |
| B-A | null | null | 0 |

Brief naming: A-C = -(C-A), B-C = -(C-B), C-D = -(D-C), D-A as above. Only C-B isolates the CogniCode Core benefit over LSP; C-A confounds LSP with Core.

## Cost, time and verified facts

| arm | median tokens (in+out) | median wall ms | wall p50 | wall p95 | verified/1000 tok | verified/1000 tok (cache-incl) | median first-evidence ms | cost per accepted (tok) |
|---|---|---|---|---|---|---|---|---|
| A | 28481 | 29700 | 29700 | 46748 | 0.000 | 0.000 | 1608 (n=8/8) | null (accepted=0) |
| B | 41103 | 37159 | 37159 | 45765 | 0.000 | 0.000 | 1784 (n=8/8) | null (accepted=0) |
| C | 38484 | 37344 | 37344 | 60777 | 0.000 | 0.000 | 1665 (n=8/8) | null (accepted=0) |
| D | 38334 | 38074 | 38074 | 52414 | 0.000 | 0.000 | 1758 (n=8/8) | null (accepted=0) |

USD cost: NOT_RUN (the receipt carries no pricing; none is estimated). Cache tokens are reported only in the cache-inclusive sensitivity column; the decision rule uses input+output tokens.

## Coverage: what was actually invoked

| arm | sessions invoking LSP | sessions invoking CogniCore retrieval | sessions invoking Guard (D) | trace supported/unsupported/unknown |
|---|---|---|---|---|
| A | 0/8 | 0/8 | 0/8 | 157/0/17 |
| B | 0/8 | 0/8 | 0/8 | 192/0/17 |
| C | 0/8 | 7/8 | 0/8 | 206/0/24 |
| D | 1/8 | 7/8 | 0/8 | 179/0/10 |

## Power and cost for a confirmatory run (frozen method)

- paired question F1 diffs (C-A) estimable for 0 question(s) only (the rest are null); sd and n_req are not estimable from the pilot. A confirmatory size cannot be derived until answers exist at a budget where F1 is defined.

## Limits (declared, not generalised)

- 4 pilot questions (2 medium, 2 hard, 0 easy), 2 replicas each: cluster intervals rest on 4 clusters and are descriptive only.
- Attempt 2: 22/32 sessions ended `budget_exhausted` under the preregistered 12-call budget and 21/32 final answers are empty; even the 10 `completed` sessions' final texts are at most 115 chars and claim-free (blind adjudication: preamble sentences only), so every scorer F1 is null by the frozen rules. Nothing was deleted or re-scored after unmasking.
- LSP was invoked in 0/8 B sessions and 1/16 C/D sessions combined; Guard tools in 0/8 D sessions: the LSP and Guard hypotheses were effectively untested under this model/prompt/budget, independent of the empty-answer failure.
- Corpus is SEALED_UNSIGNED: pilot-grade oracle pending two human blind signatures and adjudicator sign-off.
- Holdout (Q09-Q12) and dev (Q01-Q04) were not consumed; a confirmatory run still has an untouched holdout.

