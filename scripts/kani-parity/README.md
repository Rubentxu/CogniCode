# Kani parity lane (CGH-360 / AFV-02) — prepared, NOT_RUN

This lane compares the AFV-02 BMC engine (`cognicode verify-bmc`,
pure domain `check_bmc`) against the Kani Rust verifier over the
same `step(used, limit)` implementations, per obligation. It runs
**outside Guard and outside the production process**: nothing in
`cognicode`/`cogh` invokes it, Kani is not a production dependency,
and Guard never calls Kani. PipelineK (or any local CI) invokes it
as an external command:

```bash
bash scripts/kani-parity/run-kani-parity.sh
# or: just kani-parity
```

## Current status: NOT_RUN (Kani absent, verified)

`kani` is not installed on this machine (not on PATH, not in
`~/.cargo/bin`, no rustup toolchain provides it — verified by the
supervisor and re-verified by the lane itself, which prints
`KANI_PARITY NOT_RUN reason=kani_absent` and writes a report with
`lane_status: "not_run"`, `decided: 0/51`). NOT_RUN is never PASS
and exit code 0 of the lane in this state only means "prepared";
parity (AC3/AC4 of CGH-360) remains open until Kani actually runs.

Install candidate for the supervisor's decision (pinned, **not
executed** by this ticket):

```bash
cargo install --locked kani-verifier --version 0.69.0
cargo kani setup
kani --version   # must print 0.69.0; the lane refuses other versions as NOT_RUN
```

Pinned toolchain context: the repo pins rustc 1.96.0
(`rust-toolchain.toml`); the lane checks the observed Kani version
against `pinned_kani_version` in `manifest.json` before running
anything.

## Corpus and declared denominator

Fixtures live in `crates/cognicode-core/tests/fixtures/kani_afv02/`
(SHA-256 of every file is recorded in `manifest.json`):

| Corpus | Harnesses | Obligations |
| --- | --- | --- |
| Laboratory `step` family copied verbatim (good / edge / idle × k1, k2, progress, range) | 12 | 45 (per variant: k1 3, k2 4, progress 4, range 4) |
| `queue_admits.rs` — scalar logic of the real `QueuePolicy::admits` | 1 | 4 |
| `queue_admits_mutant.rs` — control mutant (capacity guard removed) | 1 | 2 |
| **Total denominator** | **14** | **51** |

Expected verdicts in the manifest come from the independent oracle
(AFV-02 BMC + native execution of the same implementations), e.g.
edge `assert_range_k2` and edge/idle `assert_progress` are expected
failures; the mutant control's failure counts as agreement. All 14
fixtures parse under rustfmt (syntax-only validation; no Kani
typechecking has happened). The `QueuePolicy` fixture copies the
scalar logic stand-alone — a harness linked to the original crate
code is declared future work in the manifest, not silently
assumed. Cases needing semantics Kani does not support must be
classified `unsupported` per obligation (see below), never dropped
from the denominator.

## Normalization contract

`normalize_kani.py` turns per-harness captures (JSON preferred,
text fallback) into one JSON report classifying every obligation
as `pass`, `assertion_failure`, `unwinding_assertion`, `unknown`,
`unsupported`, `assumed` (assumptions of a decided harness) or
`not_run`, and computes decided/gaps/discrepancies against the
manifest expectations. Kani exit codes are logged but never used
as proof. `test_normalize.py` exercises the classifier against
**synthetic** captures only; the real 0.69.0 output schema is
unvalidated until the first real run — that gap is part of the
NOT_RUN state, and the first post-install run must reconcile it.

When Kani is present at the pinned version the lane exits non-zero
on any discrepancy or gap; only a fully decided, discrepancy-free
51/51 report is a pass.
