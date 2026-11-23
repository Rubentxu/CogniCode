# CGH-145 — the goals that load the graph go through the session, and the
# freshness walk of the pack is vouched for

Date: 2026-11-21 · Base: `092a82776fece22cf89fccbe1bd43930b570ea12`
Host: 12 cores, `Linux-7.0.0-43-generic-x86_64`, shared with other builds.

## AC1 — one seam, one differential test per goal

One point decides between the two routes:
`crates/cognicode-core/src/interface/project_graph.rs:196` (`goal_graph`),
asked by `GoalEnvironment::graph`
(`crates/cognicode-core/src/interface/goals.rs:176`). The seven goals that
load the graph ask it: `audit`, `change`, `find`, `impact`, `overview`,
`trace` and `pack`. A goal without a session — the terminal, the recipes —
still builds the graph for its call, as it always did.

The differential test of each goal lives in
`crates/cognicode-core/src/interface/goals/session_differential.rs`: the same
workspace, the same question, two routes — with a session and without one —
and the published answers compared field by field. The store of the session
counts the reads and the writes of the manifest, so the test also says that
the graph was read through the session and that it was built once.

| test | what it compares |
| --- | --- |
| `the_audit_goal_answers_the_same_with_a_session_and_without_one` | the published `audit` answer |
| `the_change_goal_answers_the_same_with_a_session_and_without_one` | the published `change` answer |
| `the_find_goal_answers_the_same_with_a_session_and_without_one` | the published `find` answer |
| `the_impact_goal_answers_the_same_with_a_session_and_without_one` | the published `impact` answer |
| `the_overview_goal_answers_the_same_with_a_session_and_without_one` | the published `overview` answer |
| `the_trace_goal_answers_the_same_with_a_session_and_without_one` | the published `trace` answer |
| `the_pack_goal_answers_the_same_with_a_session_and_without_one` | the published `pack` answer |

### The test discriminates (measured, not asserted)

With `audit` deliberately routed around the session (one line, reverted after
the experiment), only its own test failed, and it failed on the counter — not
on the answer:

```
thread 'interface::goals::session_differential::the_audit_goal_answers_the_same_with_a_session_and_without_one'
panicked at crates/cognicode-core/src/interface/goals/session_differential.rs:157:5:
the goal `audit` read the graph through the session
```

The other six kept passing. The two answers stayed equal all the time, which
is the point: an answer that does not change would not have noticed the seam
being gone.

## AC2 — the warm latency of the pack, before and after

### The freshness walk is vouched for, not removed

The walk that decides whether the graph the session holds still describes the
tree is paid on every call, and it stays:

- the walk: `service.tree_state` —
  `crates/cognicode-core/src/application/services/analysis_service.rs:380`,
  asked at `crates/cognicode-core/src/application/graph_snapshot.rs:224`;
- the hash: `is_manifest_stale` —
  `crates/cognicode-core/src/application/graph_snapshot.rs:679`, asked at
  `crates/cognicode-core/src/application/graph_snapshot.rs:226`, which reads
  and hashes every file of the tree
  (`crates/cognicode-core/src/application/graph_snapshot.rs:723`).

The content hash is what that decision cannot do without: a file can be
rewritten keeping its timestamp —a restore, a `touch -r`— and then only the
content says that the tree changed, so the modification time alone cannot
certify that the graph still describes it. Removing the walk would leave a
signal that can lie; what pays it once instead of per call is the daemon that
watches the tree (`GraphSource::Daemon`), which the product trusts in place of
re-reading the content. A session without such a watcher pays the walk on
every call, and that is the cost that remains.

### The measurement

Same script, same arguments, same tree, same host, same profile (debug); the
only difference is the binary: `before` is the one built at the base
(`092a8277`), `after` is the one built with this branch.

```
python3 scripts/measure/context_pack_ab.py \
  --server <binary> \
  --workspace crates/cognicode-core/src/application \
  --sessions 3 --rounds 5 --max-tokens 2000 --out <json>
```

Raw reports: `context_pack_ab_before.json`, `context_pack_ab_after.json`
(15 samples per case, no failed call on either side).

| case | pack p50 before (ms) | pack p50 after (ms) | Δ | noise before | noise after |
| --- | --- | --- | --- | --- | --- |
| single-flight | 250.80 | 226.44 | −9.7 % | 0.425 | 0.297 |
| file-facts-cache | 282.51 | 247.35 | −12.4 % | 0.424 | 0.342 |
| workspace-session | 383.76 | 370.56 | −3.4 % | 0.470 | 0.547 |
| hot-paths | 289.54 | 288.44 | −0.4 % | 0.278 | 0.728 |
| usage-search | 233.43 | 250.49 | +7.3 % | 0.295 | 0.891 |
| context-compressor | 234.52 | 237.57 | +1.3 % | 0.425 | 0.760 |
| dedupe-work | 238.06 | 278.41 | +16.9 % | 0.389 | 0.897 |
| facts-per-file | 233.39 | 227.32 | −2.6 % | 0.382 | 1.193 |
| most-called | 301.52 | 302.43 | +0.3 % | 0.374 | 0.558 |

- median of the nine cases: **250.80 ms before, 250.49 ms after** (−0.1 %);
- mean of the nine cases: 271.95 ms before, 269.89 ms after (−0.8 %);
- range: 233.39–383.76 ms before, 226.44–370.56 ms after;
- median of the reported noise `(p90−p10)/p50`: 0.389 before, 0.728 after;
- `smart_search_ident` p50, for scale: 8.73 ms before, 10.04 ms after.

**The warm latency of the pack does not move.** That is the honest reading:
the pack already went through the session, and the cost it pays per call is
the walk this task vouches for instead of removing. A change in the pack's
route is not claimed, because none was made.

### The noise of the host

The script records it; both runs sat on a shared machine with other builds.

| | before | after |
| --- | --- | --- |
| cores | 12 | 12 |
| loadavg before | 3.05 / 1.63 / 0.96 | 2.92 / 2.99 / 1.77 |
| loadavg after | 5.11 / 2.54 / 1.34 | 4.50 / 3.44 / 2.03 |
| first call of a session, `pack` p50 | 1102.86 ms | 900.65 ms |

The spread inside each run (noise up to 1.193 after, against 0.470 before) is
of the same order as the differences between the two runs: the per-case
deltas above are the noise of the host, not a change of the product.
