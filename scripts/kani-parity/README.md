# Kani parity lane (CGH-360 / AFV-02) — real run 2026-12-29, 51/51 decided, 1 discrepancy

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

## Current status: real run executed (Kani 0.69.0), 51/51 decided, 1 discrepancy

On 2026-12-29 the lane ran for real against Kani 0.69.0
(standalone, CBMC 6.11.0, target `x86_64-unknown-linux-gnu`;
the standalone bundle's own rustc is
`1.102.0-beta.1 (0330530c0 2026-12-21)`, distinct from the repo's
pinned stable 1.96.0 in `rust-toolchain.toml` — the lane gates on
the Kani version only). Result (`parity-report-0.69.0.json`):
`lane_status: "decided"`, **51/51 decided, 0 gaps, 1 semantic
discrepancy**; the lane exits non-zero while that discrepancy
stands. Per-harness wall time was ~0.25–0.35 s (lane total
~4.1 s, timeout budget 180 s/harness, none reached); each
capture directory also keeps a per-harness `-Z export-json`
evidence file (versions, resolved unwind, verification time,
`unsupported_constructs` — empty for all 14 harnesses).

The first real run surfaced exactly one discrepancy, classified
not hidden: `edge_range.rs` / `assert_range_step` — the manifest
oracle expected `pass`, Kani reported `assertion_failure`
(`check_step.panic.1 FAILURE 'assertion failed: y >= 0 && y <= limit'`
at `edge_range.rs:14`). The expectation was the wrong side: the
edge step returns `used + 1` whenever `used <= limit`, and the
`full` cover (`used == limit`) is SATISFIED, so `y = limit + 1`
violates the range assertion. AFV-02's own BMC oracle agrees
(edge mutant refuted at k=1 with witness `used__0=1, limit=1`;
k=2 trace `0 -> 1 -> 2` replayed by the native twin in
`afv02_bmc_verification.rs`). By supervisor/oracle decision the
single manifest expectation was corrected `pass -> fail` and the
lane re-run green: 51/51 decided, 0 discrepancies, including the
expected failures (edge range, edge k2 range, edge/idle
progress) and the queue control mutant.

Declared harness/normalizer fixes from the first real run
(case semantics and fixture hashes untouched):

- `run-kani-parity.sh`: Kani 0.69.0 standalone has no `verify`
  subcommand and no `--output-format json`; the lane now runs
  `kani <file> ... -Z export-json --export-json <key>.export.json`
  capturing regular text to `<key>.out`. Captures are keyed by
  fixture file stem (unique per row): the previous
  `variant__harness` keys overwrote progress captures with the
  later range capture of the same variant. Per-harness
  `elapsed_ms` is logged.
- `normalize_kani.py`: parses the real `regular` per-check
  blocks (`Check` / `Status` before `Description` / `Location`)
  and maps cover status `SATISFIED` to `pass` (negative form
  checked first); JSON and text verdicts merge; a lane timeout
  marker classifies obligations `unknown` instead of `not_run`.

Install record (already present on the run machine, not executed
by the lane):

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
fixtures verified under real Kani 0.69.0 in the 2026-12-29 run
(after the supervisor-decided `edge_range` expectation
correction described above).
The `QueuePolicy` fixture copies the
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
synthetic captures plus transcriptions of the real 0.69.0
`regular` output shape (per-check blocks, `SATISFIED` covers,
lane timeout marker), reconciled in the first real run.

When Kani is present at the pinned version the lane exits non-zero
on any discrepancy or gap; only a fully decided, discrepancy-free
51/51 report is a pass.
