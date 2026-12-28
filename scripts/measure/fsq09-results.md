# FSQ-09 — Worktree load measured on the real binary

Recorded run of [`fsq09_worktree_load.py`](fsq09_worktree_load.py): a synthetic,
disposable corpus (unmarked parent with 0/1/8/81 marked checkouts, a legitimate
tree of 20,005 Go files, and a 1-file Rust workspace) measured through the real
CLI (`cognicode`) and MCP (`cognicode-mcp`, stdio JSON-RPC) binaries built from
this tree. No corpus or binary is committed; the harness builds its corpus in a
temporary directory and deletes it.

- Tree revision measured: `92cac66ca86e205c0c5e219afba6ed343db0986a`
  (product sources unchanged by this task; only this harness and this record
  are added)
- Binaries: `cognicode 0.110.3`, `cognicode-mcp 0.110.3`, release profile,
  `bounded cargo build --locked --release`
- Recorded run started: 2026-12-21T16:25:59+01:00, shared machine (64 cores,
  94 GB). 157 checks, 0 harness failures, exit 0.
- Repetitions: N=7 per timed cell. p50 = median; p95 = nearest-rank
  (`ceil(0.95·N)`), i.e. the cell maximum at N=7. CLI repetitions are fresh
  processes in their own sessions (rusage from `wait4`, RSS also sampled from
  `/proc`); MCP repetitions are in-session request latencies in one daemon
  (daemon start excluded and reported separately), with daemon RSS sampled
  every 10 ms. MCP parent-rejection and cold-trace repetitions restart the
  daemon per rep.

## Thresholds fixed before measuring

Fixed at 2026-12-21T16:18:29+01:00, before the first timed run. Exceeding one
is FAIL with the measured value; thresholds were not retuned after seeing data
(one harness proxy defect was corrected — see Deviations).

| # | Regression definition (a priori) | Threshold |
| --- | --- | --- |
| R1 | Ordinary `find` (CLI+MCP, no graph coverage) builds no graph: v2 contract, no snapshot file, no rebuild announcement | any graph signal = FAIL |
| R2 | Parent `find` rejected: non-zero exit, `nested repository` diagnostic, no snapshot, no locations | p95 wall < 5 s (the product preflight budget) |
| R3 | No false absence: chosen worktree answers exactly its own declaration (main line 2, active line 4); absent symbol on a complete corpus answers empty with complete coverage, never fabricated locations | any mix/fabrication = FAIL |
| R4 | Zero own live jobs after stop (kill/cancel + daemon stop) | group empty within 2 s |
| R5 | Expected ranges on the tiny corpus: ordinary find p50 < 2 s, p95 < 5 s, RSS p95 < 512 MiB; cold trace p95 < 30 s; warm trace p95 < 5 s with no announcement and untouched snapshot; version change announces the rebuild and answers identically; marked >20,000-entry tree searched with p95 < 90 s and RSS < 2 GiB; unmarked >20,000 refused < 5 s | measured excess = FAIL |
| R6 | After cancelling a build, a small query is correct and fast (< 5 s); retained RSS after settle reported against the +1 GiB bound, temporary peak reported separately | wrong/hung query or retained > baseline + 1 GiB = FAIL |

Safety bounds of the essay itself (abort and record, never insist): per-run
hard timeouts (find 30 s, cold trace 60 s, big tree 90 s, MCP 60 s), RSS abort
above 4 GiB, CPU abort above 120 s. No run aborted.

## Results (recorded run)

Wall/latency p50/p95 in seconds. CPU is `user+sys` from rusage (CLI only; MCP
CPU is not separable per request — see Limits). RSS is the rusage peak of the
child (CLI) or the sampled daemon peak (MCP).

| cell | n | p50 (s) | p95 (s) | CPU p50 (s) | RSS p95/peak (MiB) |
| --- | --- | --- | --- | --- | --- |
| cli-parent-reject copies=0 | 7 | 0.011 | 0.016 | 0.025 | 27.0 |
| cli-parent-reject copies=1 | 7 | 0.011 | 0.011 | 0.023 | 27.0 |
| cli-parent-reject copies=8 | 7 | 0.011 | 0.016 | 0.025 | 27.0 |
| cli-parent-reject copies=81 | 7 | 0.016 | 0.017 | 0.027 | 27.0 |
| cli-find active (line 4) | 7 | 0.016 | 0.017 | 0.027 | 27.0 |
| cli-find main (line 2) | 7 | 0.016 | 0.017 | 0.028 | 27.0 |
| cli-find no-result | 7 | 0.016 | 0.017 | 0.029 | 27.0 |
| cli-trace cold (no cache) | 7 | 0.016 | 0.022 | 0.047 | 27.0 |
| cli-trace warm cache | 7 | 0.016 | 0.017 | 0.025 | 27.0 |
| cli-trace version change | 7 | 0.016 | 0.016 | 0.046 | 27.0 |
| cli-find big marked (20,005 files) | 7 | 0.803 | 0.868 | 0.811 | 27.0 |
| cli-find big unmarked (reject) | 7 | 0.105 | 0.110 | 0.116 | 27.0 |
| mcp-find active (line 4) | 7 | 0.013 | 0.039 | — | 28.0 (daemon peak) |
| mcp-find no-result | 7 | 0.006 | 0.025 | — | — |
| mcp-find parent reject (81) | 7 | 0.025 | 0.025 | — | — |
| mcp-trace cold (no cache) | 7 | 0.025 | 0.025 | — | — |
| mcp-trace warm cache | 7 | 0.004 | 0.006 | — | — |
| mcp-trace version change | 7 | 0.027 | 0.044 | — | — |
| mcp-find big marked (20,005 files) | 7 | 0.755 | 0.776 | — | 44.3 (daemon peak) |

First diagnostic: ordinary find announces nothing, so first output and
termination coincide (p50 ≈ wall p50 above). On version change the CLI rebuild
announcement reached stderr at p50 0.011 s, before the answer (wall p50
0.016 s); over MCP the first response byte is the latency above (p50 0.027 s),
and the daemon log carried the rebuild warning (`produced by another analyzer
… it is rebuilt`) in 7/7 repetitions.

Files read (product-declared, cross-checked against corpus truth):
`declarations.files_examined` = 1 on each chosen checkout (its single source),
20,005 on the big marked tree (CLI and MCP), with the single Journey location
on the expected line in every repetition. No snapshot file was created by any
ordinary find (CLI or MCP); cold trace created exactly one, warm trace left
its mtime untouched, and each version-change repetition replaced the tampered
snapshot (tampered bytes gone, this analyzer's version declared) while
answering identically to the cold answer.

Cancel and kill (one observation each, not timed cells):

- MCP cancel on the big tree: the cancelled trace answered `isError` (it did
  not silently complete); a following `inspect` of the small file answered
  correctly in 0.033 s. Daemon RSS: baseline 14.8 MiB after init, temporary
  peak 44.8 MiB during the cancelled build (+30.0 MiB), settled 40.5 MiB after
  the small query (+25.7 MiB retained above baseline). Retained and temporary
  are distinguished by the sampled series; neither is attributed to a specific
  collection, and neither resembles the incident's 23.2 GiB.
- CLI kill: a cold `trace` over the big tree was still running at 0.5 s when
  SIGTERM hit its group (exit −15); the group was empty within the 2 s grace
  (0 live members) and a following `inspect` answered correctly in 0.016 s.

## Acceptance verdicts

| AC | Verdict | Evidence in this run |
| --- | --- | --- |
| 1. Scales 0/1/8/81: parent rejected without constructor or foreign reads; chosen worktree returns its declaration; legitimate >20,000 tree | PASS | CLI rejection at 0/1/8/81 copies (p95 ≤ 0.017 s, no snapshot, diagnostic names the nested repository); MCP rejection at 81 (p95 0.025 s); active answers line 4, main line 2, `files_examined=1` each; marked 20,005-file tree searched (line 3, 20,005 files examined); unmarked 20,005 refused by the 20,000-entry limit (p95 0.110 s) |
| 2. CLI+MCP: time to first diagnostic/termination, CPU, peak RSS, group memory, constructor calls, files read, allocations, pending; cache scenarios separated | PASS with NOT_RUN sub-items | All four cache scenarios timed on both surfaces (table above); CPU/RSS/files read measured. NOT_RUN: allocations (no allocator trace); direct constructor-call count (external proxies only: announcement + snapshot create/rewrite); v2 pending facts (not evaluated by contract, never reported as zero) |
| 3. Environment/corpus/revision/repetitions/thresholds fixed before the essay; zero-graph, zero-live-jobs and no-false-absence tests mandatory; p50/p95 published; attribution limits documented | PASS | Thresholds above fixed 16:18:29 before any timed run; R1/R3/R4 checks pass on both surfaces; p50/p95 with N=7 published; limits below |
| 4. Recovery after cancel + small query: semantics, latency, retained vs temporary; no attribution of the incident's 23.2 GiB | PASS | Cancel cell and kill cell above: correct small answers (0.033 s / 0.016 s), retained +25.7 MiB distinguished from temporary +30.0 MiB on the sampled series; the 23.2 GiB is not attributed to any collection |

Definition of done: revision, discriminant cases (line 2 vs 4 across
checkouts; tampered vs warm snapshot), healthy controls (main checkout, warm
cache), exact commands and limits are recorded here and in the PR. RSS and
latency were measured per scale, never deduced from the copy count. Existing
focal tests stay green (`bounded cargo test --locked`: cognicode-core IT
single-flight/boundary/basis 20 passed; cognicode-cli IT goal-graph/upgrade
3 passed). No product code changed, so prior compatibility is untouched; no
isolated test stands in for the binary — every number above comes from the
built CLI/MCP processes. Independent supervision review is NOT_RUN here by
construction: it belongs to the supervisor, not to this worker.

## Attribution limits (what these measurements cannot say)

- Constructor calls are external proxies (rebuild announcement, snapshot
  creation/rewrite). Without instrumentation there is no direct count, and a
  warm in-session MCP answer proves only that the disk snapshot was not
  rewritten.
- Allocations are NOT_MEASURABLE without an allocator trace; RSS is the only
  memory observable. The identical 27.0 MiB rusage peak across CLI cells shows
  the floor set by the binary itself at this corpus scale; small differences
  below that floor are not attributable.
- Pending (`pending_references`) in the v2 declaration contract is *not
  evaluated*; this essay never reports it as a measured zero.
- Group memory over MCP is the sampled RSS of the daemon process (plus a
  live-members census of its group on stop); no per-group cgroup accounting
  was available inside the essay sandbox.
- The synthetic copies carry one marker and one file each, and the big tree
  holds minimal type declarations: admission, rejection and streaming-search
  costs are measured, but full-checkout parse/resolution load of 81 real
  copies is not reproduced. Nothing here extrapolates RSS or latency to the
  incident topology; the 23.2 GiB peak remains unattributed.
- Shared-machine noise applies; at N=7 the p95 is the cell maximum.

## Deviations

- D1 (harness proxy, thresholds untouched): the first full run flagged 3/7 MCP
  version-change repetitions as FAIL because its proxy required the rebuilt
  snapshot to differ byte-for-byte from the warm one. A deterministic rebuild
  can reproduce the pristine bytes exactly, so byte-equality proves nothing.
  A focused probe showed the correct product behavior in 4/4 trials (daemon
  warns `produced by another analyzer … it is rebuilt`, tampered bytes
  replaced, answer correct). The proxy was corrected to *tampered bytes gone
  and this analyzer's version declared*, the a-priori thresholds were kept,
  and the full essay was rerun; the table above is the rerun (157/157 PASS).
  The first run's record was preserved outside the tree.
- D2 (build location): binaries were built with `CARGO_TARGET_DIR` and
  `SCCACHE_DIR` under `/tmp` instead of the machine-global target directory,
  which the essay sandbox cannot write. The build itself ran through
  `bounded` exactly as briefed, from this worktree.

## Reproduce

```sh
# from the CogniCode worktree root; bounded caps the build at 4 jobs
bounded cargo build --locked --release -p cognicode-cli -p cognicode-mcp
python3 scripts/measure/fsq09_worktree_load.py --reps 7 --out /tmp/fsq09.json
# focal tests for the measured surface
bounded cargo test --locked -p cognicode-core --test it -- \
  graph_builds_are_single_flight the_boundary_governs_inventory_and_cache \
  the_graph_goals_publish_their_basis
bounded cargo test --locked -p cognicode-cli --test it -- \
  a_goal_declares_the_graph_it_needs \
  the_first_query_after_an_upgrade_says_it_is_rebuilding
```

The harness exits non-zero if any a-priori threshold fails, and prints the
same tables this record summarises.

## CGH-333 — opt-in instrumentation, event-barrier quick suite

The instrumentation added in this branch is inert unless the process
environment asks for it: no event is written without
`COGNICODE_MEASURE_LOG`; the counting allocator is only installed by the
`measure-alloc` feature and armed by `COGNICODE_MEASURE_ALLOC=1`. Each
request appends `request_start`, `request_cancel` (with `matched`) and
`request_end` (outcome, `cancelled_flag`, counter deltas) before the server
closes. Counters: constructor calls, source files read, pending references
evaluated by the build, allocation count and bytes.

### Quick suite (`--quick --reps 7`)

- Worktree revision measured by the harness: `f56d1baaa09e68ca222e8e8b751517b81e8c4d6f`
- Binaries: debug profile built with
  `--features cognicode-cli/measure-alloc,cognicode-mcp/measure-alloc`,
  sha256 `49fea11819fe0bd8be465bd3ecc87c263e5974527a3ae6717e64236c7ab57a94` (cognicode) /
  `797d43ce8baec131c33ce38aee2d78e4fcba10f5fd40141be59450cf0bb21d4e` (cognicode-mcp)
- Environment: Linux-7.3.9-ogc1.1.fc45.x86_64-x86_64-with-glibc2.44, 64 CPUs,
  94.2 GiB RAM, python 3.15.3; shared machine
- Started 2026-12-28T16:44:44+0100, duration 14.61 s; N=7 per timed cell;
  181 checks, 0 failures, exit 0
- `NOT_RUN` (19 explicit entries): the 16 full-matrix cells
  (0/1/8/81 worktrees and >20,000-entry tree) are kept for integration and
  traversal changes and are not run in quick mode; v2 pending evaluated is
  NOT_RUN because the contract declares `graph_coverage_evaluated=false`
  (never reported as zero).
- Statistics describe the recorded N only: p50 is the median, p95 is
  nearest-rank (= the maximum at N=7), max published with N. No
  tail-stability claim is made at this N.

| cell | N | median p50 (s) | p95 (s) | max (s) | CPU p50 (s) | RSS p95 (MiB) | constructor calls | source reads | pending evaluated | allocs | alloc MiB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| cli-find-v1-cold-graph | 7 | 0.048 | 0.048 | 0.048 | 0.116 | 37.6 | 7 | 14 | 0 | 125776 | 17.9 |
| cli-find-v1-warm-graph | 7 | 0.037 | 0.042 | 0.042 | 0.056 | 35.1 | 0 | 7 | 0 | 117138 | 14.0 |
| cli-find-v2-minimal | 7 | 0.037 | 0.042 | 0.042 | 0.054 | 33.7 | 0 | 7 | NOT_RUN | 116067 | 13.9 |
| cli-find-v2-distinct-query | 7 | 0.037 | 0.048 | 0.048 | 0.055 | 33.6 | 0 | 7 | NOT_RUN | 115878 | 13.9 |
| cli-trace-cold-nocache | 7 | 0.048 | 0.048 | 0.048 | 0.117 | 37.7 | 7 | 14 | 0 | 127953 | 17.8 |
| cli-trace-warm-cache | 7 | 0.037 | 0.048 | 0.048 | 0.055 | 35.1 | 0 | 7 | 0 | 119315 | 13.9 |
| cli-trace-version-change | 7 | 0.048 | 0.048 | 0.048 | 0.116 | 37.6 | 7 | 14 | 0 | 129927 | 18.2 |
| mcp-find-v1-cold-graph | 7 | 0.125 | 0.159 | 0.159 | 0.130 | 50.1 | 7 | 14 | 0 | 1052454 | 117.0 |
| mcp-find-v1-warm-graph | 7 | 0.025 | 0.031 | 0.031 | 0.030 | 54.3 | 0 | 7 | 0 | 210093 | 24.2 |
| mcp-find-v2-minimal | 7 | 0.025 | 0.119 | 0.119 | 0.020 | 52.6 | 0 | 7 | NOT_RUN | 329594 | 37.3 |
| mcp-trace-cold-minimal | 7 | 0.123 | 0.131 | 0.131 | 0.130 | 50.4 | 7 | 14 | 0 | 1052731 | 116.7 |
| mcp-trace-warm-minimal | 7 | 0.029 | 0.033 | 0.033 | 0.030 | 54.6 | 0 | 7 | 0 | 210499 | 23.9 |

Reading the counters: find v1 (`include_graph_coverage: true`) builds the
graph once on cold (7 constructor calls over 7 runs, 2 source reads per
run) and serves warm with 0 constructor calls and 1 freshness read per run;
ordinary find v2 calls the constructor 0 times, creates no snapshot, reads
the single source once per run and leaves pending NOT_RUN; trace separates
cold (constructor 1/run), warm (constructor 0, snapshot untouched) and
version change (constructor 1/run rebuilding the tampered snapshot); v1
pending is evaluated (empty pending list on the 1-file tree, reported 0 as
evaluated, not inferred).

### Lifecycle observation (AC1)

- `mcp-cancel-minimal`: `request_start` observed before the withdrawal,
  inotify IN_OPEN barrier saw `a.rs`,
  `request_cancel` recorded `matched=true`,
  classification `cancelled` (outcome `cancelled`),
  end observed in 0.107 s, no stray reads after end,
  counters build=1,
  files_read=1,
  pending_evaluated=0,
  allocs=133853 (14.8 MiB);
  follow-up query correct in 0.044 s; RSS baseline
  33.8 MiB, peak 52.6 MiB (temporary
  +18.8 MiB), settled 52.6 MiB
  (retained +18.8 MiB, within the +1 GiB bound).
- `mcp-cancel-minimal-foreign`: an unknown request id and a late cancel for
  an already ended request are both recorded `matched=false`; the next
  request answers `ok` without inheriting a cancellation.
- `cli-kill-minimal`: start event observed before SIGTERM, kill while running
  (rc -15), lifecycle `ended_without_record`, group empty after stop
  (0 live members), follow-up query correct in
  0.038 s.

### Discriminant controls and mutation (DoD)

- Healthy control: the quick suite above (181 checks, 0 failures) and an
  uninstrumented run without `COGNICODE_MEASURE_LOG`: ordinary find returns
  the v2 answer with no log file; with the log but without
  `COGNICODE_MEASURE_ALLOC=1`, `alloc_instrumented=false` and the allocation
  counters are omitted rather than reported as measured.
- Mutation / case that used to escape: `python3 -m unittest -v
  scripts/measure/test_fsq09_harness.py` (26 tests, OK). A fake producer
  that ignores the withdrawal stays `active` past the deadline and the
  verdict FAILs (`test_active_producer_past_deadline_is_detected`); a process
  that died before starting FAILs `dead_before_start` and is never sent a
  cancellation (`test_dead_before_start_is_detected_and_no_cancel_sent`).
  Work finished before the withdrawal is `finished`; a withdrawal that
  matches a live request which already produced its answer is distinguished
  as `finished_after_withdrawal`; a foreign/late cancel is recorded
  unmatched and passes.
- `cancelar.py` on a 2,501-file Go workspace against the built
  `cognicode-mcp`: exit 0, `idle_files=0, first_files=1, during_grace=0,
  later_unique_files=0, inspect_ms=27.4, inspect_ok=true`, find reply
  `cause=cancelled`.
- Rust validation: `cargo clippy` on the three touched packages with the
  measure-alloc features reported no warnings; `cargo test --locked -p
  cognicode-mcp --lib` passed 164 tests; rustfmt --check on the touched
  files was clean.

### NOT_RUN and limits in this run

- Full matrix cells (0/1/8/81 worktrees, >20,000 entries) are NOT_RUN in
  quick mode by design; run `fsq09_worktree_load.py --reps 7` without
  `--quick` for integration/traversal changes.
- v2 pending evaluated is NOT_RUN (contract does not evaluate it).
- MCP per-request CPU is a process-wide delta over sequential requests; MCP
  peak RSS is sampled every 10 ms; allocations require `measure-alloc`.
- Quick-run numbers come from debug binaries and are not comparable to the
  release baseline above; thresholds were unchanged and all passed.
- Independent supervision review is outside this worker and remains pending.

