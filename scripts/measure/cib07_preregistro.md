# CIB-07 preregistration (CGH-352) — frozen before any measurement

This document is the first commit of CGH-352. Nothing in it may change
after results are seen; corrections are new commits *after* the results
they correct, with the original preserved here.

The machine-readable twin is `cib07_preregistro.json` (same design
parameters and the corpus hash). If they ever disagree, this markdown
file governs and the disagreement is a defect to report.

## Base and corpus

- Branch `feat/cgh-352-context-ablation`, worktree
  `.worktrees/cogni-352abl`, base
  `cbceebb47d38012a35a197d70f7046939ec6289c` (origin/main). Verified at
  preregistration: HEAD equals the base, tree clean.
- Reserved corpus: `scripts/measure/cib07_corpus.json`,
  **sha256 `00e7564219d7054a9945e3163073d91a232c1ea084dc57b36c93ed6763e71d8a`**,
  18 cases at `base_revision` above, in the CPK-06 corpus format and
  trees (`app`/`cli`/`mcp`, Rust only).
- Composition (positive cases): each family `locate`, `diagnose`,
  `impact`, `edit` carries **2 identifier + 2 natural** cases (16).
  `locate` and `diagnose` are paired targets (same expected symbol
  asked in both styles); `impact` and `edit` use distinct targets per
  style. Natural impact cases carry no anchor: the described symbol
  is named only in the case note, so no arm receives its identifier.
- Negatives (declared absences of coverage): one natural `locate`
  (browser rendering, absent from `app`) and one natural `diagnose`
  (settings-file upgrade, absent from `cli`).
- Every expected symbol's declaration window was verified against the
  tree at the base revision before sealing (name present inside the
  declared lines; impact dependents verified at their call sites).
- Declared coverage absences beyond the two negatives: the reserved
  corpus covers Rust only (`app`/`cli`/`mcp` trees). No Kotlin, Go or
  TypeScript case is measured here. The CPK-06 frozen corpus
  (22 cases, `crates/cognicode-core/testdata/pack_eval/corpus.json`)
  is reused only through the conditional rerun below; its registered
  report is the historical denominator for the CGH-127 diagnosis.

## Operations ablated and instruments (all pre-existing; no new engine)

| Operation contrast | Instrument | Arms |
| --- | --- | --- |
| pack vs no-pack retrieval; identifier vs natural query | `context_pack_ab.py` on the reserved corpus | `lexical`, `lexical_ident`, `idf`, `codebase_map`, `ppr`, `graph_tools`, `hybrid` (pack), `diff_seed` (pack `--change-scope`, the delta arm) |
| navigable evidence | `pack_levels_walk.py` on the reserved corpus | `pack_only`, `pack_links`, `pack_links_inferred`, `files` |
| delta vs repetition; cold vs warm pack | `change_pack_ab.py` (own fixture) | `pack` cold (fresh cache per run) and warm, `pack-wide`, vs `diff`, `grep_lines`, `grep_files` |
| same question + same model, with/without pack (billed tokens) | `pack_agent_flow.py`, declared subset below | `no_pack`, `with_pack` |
| `ctx` navigation (identifier cases only) | `ctx usages <symbol>` per AGENTS.md contract | engine actually used + fallbacks counted per call from stderr |

### Frozen commands (planned; binary paths under the declared target dir)

```sh
CARGO_TARGET_DIR=$WT/target-352 cargo build -p cognicode-mcp -p cognicode-cli
python3 -I scripts/measure/context_pack_ab.py --server $WT/target-352/debug/cognicode-mcp \
  --corpus scripts/measure/cib07_corpus.json --repo . --sessions 2 --rounds 3 \
  --max-tokens 2000 --allow-revision-mismatch --out scripts/measure/cib07_receipt_arms.json
python3 -I scripts/measure/pack_levels_walk.py --binary $WT/target-352/debug/cognicode-mcp \
  --corpus scripts/measure/cib07_corpus.json --repo . --max-tokens 2000 \
  --allow-revision-mismatch --out scripts/measure/cib07_receipt_levels.json
python3 -I scripts/measure/change_pack_ab.py --cognicode $WT/target-352/debug/cognicode \
  --runs 7 --out scripts/measure/cib07_receipt_change.json
python3 -I scripts/measure/pack_agent_flow.py --server $WT/target-352/debug/cognicode-mcp \
  --corpus scripts/measure/cib07_corpus.json --repo . --arm no_pack \
  --cases r352-locate-explanation-verification-id,r352-locate-explanation-verification-nl,r352-locate-doctor-report-id,r352-locate-doctor-report-nl \
  --max-calls 12 --max-tokens 6000 --out scripts/measure/cib07_receipt_agent_nopack.json
python3 -I scripts/measure/pack_agent_flow.py --server $WT/target-352/debug/cognicode-mcp \
  --corpus scripts/measure/cib07_corpus.json --repo . --arm with_pack \
  --cases r352-locate-explanation-verification-id,r352-locate-explanation-verification-nl,r352-locate-doctor-report-id,r352-locate-doctor-report-nl \
  --max-calls 12 --max-tokens 6000 --out scripts/measure/cib07_receipt_agent_pack.json
```

Environment for every run: `TMPDIR=$WT/../dtl-cgafb1/tmp352` (the
workspace-level tmp dir named in the brief), `CARGO_BUILD_JOBS=4` for
builds, host load recorded by the instruments where they record it.

Agent subset declaration: 4 locate cases (2 paired targets ×
identifier/natural) × 2 arms = **8 sessions**, 1 repetition per arm
(declared n=1; the agent is not deterministic, so each receipt is a
dated sample, never a constant). Same question, same model (runtime
default; the receipt records model and endpoint), same budgets and
timeouts across arms, fresh session per run. The remaining 14 reserved
cases are covered by the deterministic arms; the agent-flow denominator
reached is declared in the analysis, not extrapolated.

`ctx` probe declaration: for the 8 identifier positive reserved cases,
run `ctx usages <required-symbol>` from the worktree root; record per
call the engine announced on stderr (CogniCode / codegraph / section
fallback), exit status, and whether stdout names the expected file.
Natural-language `ctx` queries are **NOT_RUN by design**: the `ctx`
contract in AGENTS.md takes a file+position or a symbol name, it has
no natural-language query surface to ablate.

Conditional CPK-06 rerun: `context_pack_ab.py` over the frozen CPK-06
corpus at HEAD (same sessions/rounds/budget, `--allow-revision-mismatch`)
runs **only if** the primary arms above complete within the 60-minute
attempt budget. If it does not run, its status is NOT_RUN with cause
"attempt budget exhausted after the primary reserved arms" and the
CGH-127 diagnosis rests on the registered CPK-06 report plus the
reserved results at HEAD.

## Cold/warm controls (as each instrument implements them; nothing added)

- `context_pack_ab.py`: one `warm_up` sequence per session (composite
  + ranker calls); `warm_up_ms` is recorded per session/tree as the
  cold session-build cost, and all arm latencies are measured on the
  warm session over 3 rounds (6 samples per case at sessions=2).
- `pack_levels_walk.py`: harness warm-up per session, fresh
  `XDG_CACHE_HOME` per invocation; the report's own cold/warm fields
  (if any) are reported as recorded.
- `change_pack_ab.py`: pack timed cold (fresh cache each run) and
  warm (one cache, first run discarded as cold), 7 runs per case.
- `pack_agent_flow.py`: every run starts a clean session/MCP server;
  all arms are symmetric cold starts.

## Metrics and honesty rules

Per arm/family/style: effective queries (calls), provider tokens
(agent arms only; supplied by the provider, cache-read reported
separately), tokenizer tokens (kept apart and labelled by tokenizer:
server `lexical-v1` budget usage inside pack answers; `tiktoken`
`o200k_base` in `pack_levels_walk.py` where available — bytes are never
converted to tokens silently), latency p50/p95 with sample counts, and
recall@5/@10, MRR, presence, abstention, false positives on negatives.
A failed call is counted apart and enters no average. USD cost is
NOT_RUN (no pricing in any receipt, as in CIB-06). Tool-output token
estimates, where an instrument produces them, are estimation and are
never summed with provider usage.

## Predeclared NOT_RUN

- **CIB-03 twelve-question agent ablation: NOT_RUN.** The sealed
  corpus pins commits in sibling repositories (`CogniCode`
  `6c838c56…`, guard, explorer) and its seal status is
  SEALED_UNSIGNED_PENDING_HUMAN_SIGNATURE. This task's brief allows
  only the exclusive CogniCode worktree; checking out sibling
  snapshots here would break that scope. Denominator reached instead:
  the 18 reserved cases above (16 positive + 2 negative) at
  `cbceebb…`, of which 8 sessions are agent-flow sessions.
- **`ctx` natural-language family: NOT_RUN** (no NL query surface;
  see probe declaration).
- **USD pricing: NOT_RUN** (no price table in the receipts).
- **CPK-06 rerun: conditional** (rule above).

## Decision rules frozen in advance

- AC3 frontier: plot cost (tokens where billed, otherwise tokenizer
  tokens / bytes read, always labelled) against coverage (recall /
  presence) per arm and style. The opt-in rule selects, per query
  shape (identifier vs natural) and family, the cheapest operation
  whose measured coverage is not below the best measured coverage in
  its cell. **No default changes**: the rule is a documented opt-in
  recommendation only; nothing in the product changes in this task.
- AC4 bottleneck: name the dominant cost from the traces (latency and
  bytes by arm/phase, budget omissions, abstentions) and propose the
  smallest correction, or recommend not changing the product.
- CGH-127 ("0/3 vs 6/6"): diagnose from primary records — the CGH-127
  task file (unchanged 9-case set, 1 session × 1 round, release binary,
  revision not captured), the CPK-06 registered report (22 frozen
  cases, debug binary, recall@10 over samples), and the reserved
  results at HEAD. State exactly what each figure measured and what,
  if anything, changed in between.
