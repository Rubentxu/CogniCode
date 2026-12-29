# AFV-10 — Loop invariants and separate termination (CGH-368)

Extends the Rust verification profile to `while` loops over pure
scalar local state. The scalar profile (`rust-scalar-v1`, AFV-01)
is unchanged: loops stay `Unsupported` there. The loop profile is
the distinct `rust-loop-v1`; a report claims it only for the
operations whose VCs were actually discharged.

## Shape accepted

One free function `init*; while guard { body } tail` over scalar
parameters (`i32`/`usize`/`bool`) and scalar locals. Loop-carried
state is every parameter/local the body writes plus every
init-local the guard reads (a guard-read local persists across
iterations even when never assigned — the stuck-loop case).
`+=`/`-=` on a scalar local lower to the equivalent checked
assignment. Nested/multiple loops, `for`, `return` inside
init/body, methods, calls, heap and I/O are refused as
`Unsupported` with a span. Analysis is purely syntactic; the only
code ever executed is the lowered IR (concrete replay).

## Verification conditions

Inductive mode discharges, per symbolic path (checked-arithmetic
overflow guards included in the antecedent):

| Obligation | Query (negated conclusion must be UNSAT) |
| --- | --- |
| `feasibility` | `Pre ∧ init` satisfiable (else `Vacuous`) |
| `initiation` | `Pre ∧ init ⇒ Inv[state₀]` |
| `preservation` | `Pre ∧ Inv ∧ guard ∧ body ⇒ Inv[state′]` |
| `exit_post` | `Pre ∧ Inv ∧ ¬guard ⇒ Post[out := tail]` |
| `variant_nonneg` | `Pre ∧ Inv ∧ guard ⇒ variant ≥ 0` |
| `variant_decrease` | `… ∧ body ⇒ variant′ < variant` |

The last two rows are the **termination axis**, published
separately (`termination: proved | refuted | not_proved |
not_applicable`). All partial VCs proved + termination proved ⇒
`proved_in_model`. All partial VCs proved without a proved
variant ⇒ `partial_correctness_proved` with
`pending = [termination:variant_nonneg, termination:variant_decrease]`
(or the exact failed sub-obligation). Termination is never
inferred from partial correctness or from a timeout.

Bounded mode (`--bound k`, k ≤ 16) unwinds BMC-style: invariant
and exit postcondition are checked on prefixes `0..=k`, then
`guard@k` reachability decides sufficiency. Guard still reachable
at `k` ⇒ `insufficient_bound`; guard false at `k` for every
modelled input ⇒ `bounded` with scope text stating explicitly
that this is *not* an inductive proof and *not* a termination
proof. Bounded mode supports a single init/body path; branching
bodies belong to inductive mode.

Every `SAT` refutation is replayed concretely through the lowered
IR and attributed to the exact obligation (`pending` names it);
overflow during replay is its own state; a witness that does not
reproduce is `failed`, never a published refutation. Undecided
queries are `open`. The report declares its scope
(`inductive…` / `bounded(k=N)…`) in-band.

## Oracle comparables (executed, `fixtures/loop-invariants/`)

Kani 0.69.0 standalone and Flux 9f00f61 (nightly-2026-11-23,
flux-driver lane as in `fixtures/flux-parity/run.sh`), logs in
`fixtures/loop-invariants/evidence/` via `run-oracles.sh`:

| Property | rust-loop-v1 | Kani | Flux | Comparable? |
| --- | --- | --- | --- | --- |
| counter `out == n` | proved (VCs) | — | proved (inferred invariant) | yes |
| accumulator `out == 2n`, inv `acc == 2i` | proved (explicit invariant) | proved at `--default-unwind 12` | cannot prove (postcondition + strict overflow) | partial: Flux infers invariants from qualifiers; the relational equality is not inferred — declared non-comparable |
| bound mutant `i <= n` | `exit_post` refuted (witness n=0 reproduced) | assertion failure at unwind 12 | — | yes (witness reproduced both sides) |
| shallow unwinding k=2/k=3, n ≤ 10 | `insufficient_bound` | verification failed/undetermined at `--default-unwind 3` | — | yes: both refuse to conclude |
| stuck loop (never advances `i`) | partial correctness only; `variant_decrease` refuted | — | exit postcondition proved (the loop diverges for n > 0) | no: Flux has no separate termination obligation — declared non-comparable |

Non-comparables are capabilities, not verdicts to average: Flux
synthesizes loop invariants by liquid inference and checks
refinement safety of reachable exits; it does not discharge a
declared-variant termination obligation. Kani/CBMC unwinds to a
bound; sufficiency is the caller's unwinding argument, whereas
rust-loop-v1 decides guard reachability at `k` in-band and keeps
`bounded` distinct from the inductive result.

## Independent fixtures (AC4)

- `fixtures/loop-invariants/task_progress.rs` — `drain_tasks`:
  backlog task draining (`completed + remaining == total`),
  certified `proved_in_model` with variant `remaining`.
- `fixtures/loop-invariants/project_timeline.rs` — `plan_span`:
  project week counter (`planned + start_week == week`),
  certified; its `week <= horizon_week` mutant is refuted at
  `exit_post`.

Only these operations are claimed under `rust-loop-v1`; the
fixtures assert nothing about storage, calendars or policy.

## Corpus

- Core: `crates/cognicode-core/tests/it/afv10_loop_invariance.rs`
  (14 tests: native-twin grid, scalar-profile refusal, timeout ⇒
  `open`, unsupported backend, malformed specs, accumulator +
  termination proved, bound/body mutants attributed exactly,
  partial-without-variant, wrong-variant refutation, BMC
  insufficient vs sufficient bound, vacuous, both fixtures).
- CLI: `crates/cognicode-cli/tests/it/afv10_verify_loop_command.rs`
  (1 test over the real `verify-loop` binary).
- Regression: AFV-01/02/03/09 core corpus and CLI arms unchanged
  (see the task report for counts); `rust-scalar-v1` refuses loops
  exactly as before.
