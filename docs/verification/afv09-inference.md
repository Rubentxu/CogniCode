# AFV-09 — Selective inference of scalar refinements (CGH-367)

Selective refinement inference over the AFV-01 scalar engine and
the AFV-03 modular checker: candidate predicates (intervals,
comparisons, affine relations, output facts, instantiated callee
preconditions) are generated in a bounded set and classified
through the same SMT port, so an open goal either closes under
explicitly admitted hypotheses or stays open with its proven
facts and refuting witness named. Inference never weakens the
goal, never admits output facts as hypotheses, and never turns a
candidate into binding project intent.

Code: `crates/cognicode-core/src/domain/verification/inference.rs`
(use cases `infer_refinements` / `infer_call_refinements`, plus
`infer_symbol` in `application/verification.rs`); tests:
`crates/cognicode-core/tests/it/afv09_inference.rs` (12 tests);
Flux expansion: `fixtures/flux-parity/inf-*` executed by the
existing lane runner.

## Roles, classes, and the three guardrails

Every candidate carries a role (`candidate`, `proven_fact`,
`admitted_hypothesis`) and a class (`proven`, `admitted`,
`candidate`, `discarded_incompatible`, `discarded_not_proved`,
`open`, `out_of_fragment`) plus a published reason. There is no
fourth role: promotion to an obligation stays the composing
consumer's decision, mirroring the consultive-only disposition
for inferred material in `context_pack::formal`.

1. **The goal is fixed.** The closing search strengthens only
   the precondition side and always re-proves the original
   `post`, whose text and digest define the goal identity
   (`goal-<digest>` over symbol + pre/post texts + body digest).
   A weakened postcondition is a different goal identity, never
   a way to close this one. Output-scope candidates are
   classified (`proven` / discarded / `open`) but are never
   admitted as hypotheses, so a goal cannot close by assuming
   facts about its own return value.
2. **Empty domain proves nothing.** When `Pre ∧ path` is
   unsatisfiable the disposition is `VacuousPre`: every
   candidate is preserved as `open`, nothing is proven, nothing
   closes. An empty precondition is not success.
3. **Admitted ≠ proved.** A hypothesis the search had to assume
   is published with its identity (`cand-<digest>`) and role
   `admitted_hypothesis`; the disposition is
   `ClosedUnderAssumptions`, never `ProvedInModel`.

Generation is capped (`InferenceOptions::max_candidates`,
default 64), deduplicated by rendered predicate, and skips
restatements of precondition atoms. Constants come first from
the refuting witness (boundaries ±1), then small constants,
contract constants, and body constants. Caller-supplied
candidates (`extra_candidates`) are validated against the
linear fragment; nonlinear, conditional, unparseable, or
undeclared-variable predicates are kept as `out_of_fragment`
with their reason. Solver `Unknown`/timeout and backend failure
keep candidates and the goal `open` with the reason — state is
preserved, never upgraded.

Search: singles first, then a greedy maximal compatible set,
pruned of hypotheses whose removal still closes. It is
selective and incomplete by design; failure reports the open
goal with the refuting witness (`explanation` diagnostics name
it), instead of a fabricated close.

## Explanation by identity (AC4)

`explain_goal(report, goal_id)` and
`explain_obligation(reports, goal_id)` return only the goal and
its proven facts for that identity; an unknown identity returns
`None` (never the whole report). Candidate and admitted
identities are stable published strings, so a context pack or
Guard can record `goal_id` / `cand-…` once and look facts up
later without running inference again — demonstrated in
`context_pack_and_guard_observe_identity_without_reinferring`
(the lookup runs zero additional solver queries, and no
candidate serializes with a binding-intent role). The Guard
repository itself is out of scope for this slice; observability
is proven at the CogniCode API level the consumer composes.

## Measured inference matrix (own engine, Z3)

Cost unit is solver queries through the port, counted inside
the run. Classes partition each candidate total.

| Case | Initial | Disposition | Total | Proven | Admitted | Candidate | Disc. incompat. | Disc. not proved | Open | Queries |
|---|---|---|---|---|---|---|---|---|---|---|
| progress-open (`step`, pre `true`) | Refuted | ClosedUnderAssumptions (`used < limit`) | 59 | 1 | 1 | 36 | 2 | 19 | 0 | 151 |
| clamp-proved | Proved | AlreadyProved | 19 | 3 | 0 | 6 | 3 | 7 | 0 | 37 |
| clamp-unbounded | Refuted | ClosedUnderAssumptions (`x <= 0`) | 41 | 3 | 1 | 19 | 3 | 15 | 0 | 95 |
| idle-incorrect (`out == used + 1`) | Refuted | Open | 49 | 3 | 0 | 29 | 4 | 13 | 0 | 155 |
| empty-pre | Vacuous | VacuousPre | 23 | 0 | 0 | 0 | 0 | 0 | 23 | 1 |
| timeout-stub | Open | Open | 37 | 0 | 0 | 0 | 0 | 0 | 37 | 39 |

Negative cases, verbatim in tests: the idle body's tempting
`out == used + 1` output candidate is `discarded_incompatible`
(the body contradicts it under every input); `x > 100` under
`x < 10` is `discarded_incompatible`; `out >= 5` for the clamp
under `0 <= x < 10` is `discarded_not_proved`; three supplied
out-of-fragment candidates are preserved with reasons. The
modular case (`advance` → `inc_bounded`) closes by admitting
the instantiated callee-precondition atom `used < limit`
(scope `call`, kind `callee_precondition`).

## Flux matrix expansion (AC3)

Executed with the CGH-361 technique (`flux-driver` direct,
`-Fverify=on -Ffull-compilation=on`, `RUSTC_WRAPPER` empty) via
`fixtures/flux-parity/run.sh`, extended with the three `inf-*`
crates. Versions, re-recorded by the runner and byte-identical
to the CGH-361 closure: Flux `9f00f61 (2026-12-24)`, rustc
`1.102.0-nightly (137d1d494 2026-11-22)`, toolchain
`nightly-2026-11-23-x86_64-unknown-linux-gnu`. The original
seven evidence logs are unchanged; their verdicts reproduced
in this run (accepted: good/range, good/progress, idle/range;
rejected: edge/range, edge/progress, idle/progress,
real-queuepolicy-admits as `FluxRejectedNotEstablished` — see
the AFV-03 record). The three `inf-*` verdicts above are
unchanged under the CGH-376 flags; the real sheet has since
become `Accepted` there (CGH-376, std extern specs resolved) —
see the AFV-03 record for the updated denominator.

New cases (all three Flux-rejected as stated; each rejection
classified with the existing `classify_rejection` /
`compare_verdicts`, native replay as independent oracle):

| Case | Flux | Own engine as stated | Native oracle | Parity | Inference |
|---|---|---|---|---|---|
| `inf-step-progress-missing-hyp` | Rejected E0999, postcondition cannot be proved (else branch) | Refuted | `step(5,3)=5` violates progress | AgreeRefutedConfirmed | Closes under admitted `used < limit` |
| `inf-clamp-range-unbounded` | Rejected E0999, `v <= 10` cannot be proved | Refuted | `clamp_nonneg(20)=20` violates `v <= 10` | AgreeRefutedConfirmed | Closes under admitted `x <= 0` |
| `inf-mod-advance-call` | Rejected E0999, callee precondition `x < l` cannot be proved at the call | Refuted (call obligation) | `advance(5,3)`: call obligation violated (`5 < 3` false) though return arithmetic holds | AgreeRefutedConfirmed (obligation) | Closes under admitted call atom `used < limit` |

Decided/open accounting for the new sub-matrix: 3 comparable,
3 decided by both sides, 0 open, 0 discrepancies among decided
cases. Inference cost/impact for these shapes is the measured
table above (37–155 solver queries per goal, candidate totals
19–59, admitted sets of size ≤ 1 in every closing case).

Prepared sheets for the three cases live in
`flux_lane::inference_sheets()`; they are not folded into
`all_sheets()`, so the CGH-361 denominator (7 comparable, 6
decided agreement, 1 not established, 0 discrepancies) is
unchanged.

## Limitations

- Linear scalar fragment only (the AFV-01 profile plus linear
  candidate predicates); no heap, no adopted business
  contracts, as scoped.
- The closing search is greedy and incomplete: a goal whose
  closing set escapes singles/greedy-maximal construction
  stays `open` with its witness, by design.
- No CLI surface in this slice: consumers use
  `infer_symbol` / `infer_call_refinements` and the explanation
  lookup. Timeout behavior is bounded per query by
  `InferenceOptions::timeout_ms` through the solver port.
