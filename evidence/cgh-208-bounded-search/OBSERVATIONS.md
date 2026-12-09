# CGH-208 — the content search answers within the bound it declares

Date: 2026-11-23 · Repo `CogniCode` · Branch `feat/perf/cgh-208-bounded-search`
· Instrument `scripts/measure/bounded_content_search.py`

## What was measured, and with what

The instrument speaks the real MCP transport (`tools/call search_content`)
against the real server binary. It records the wall time of the call, the CPU
time the server spent on it, the coverage status the answer published, and
whether an answer arrived at all — a timeout is not an answer, and an answer
that never came is reported as such instead of as a number.

```sh
python3 scripts/measure/bounded_content_search.py \
    --server <ruta del binario de cognicode-mcp> \
    --workspace /tmp/cgh208-corpus
```

The corpus is the same in both arms: **50 001 files of 65 B** (`/tmp/cgh208-corpus`),
so the tree is above the 2 MiB threshold the index policy measures and the
cold build of the text index is paid inside the call. The two runs of every
arm are the cold one (the index is built) and the warm one (the index is
reused).

## BEFORE — the binary of `main`, no bound on the walk

`before.json` — cold 3,786 s, `coverage=complete`, 50 001 files read,
`indexed_now=50001`. The walk finished the tree, so the answer could honestly
say it covered it — and the tree it covered was as big as the corpus asked for.
The only thing that could stop a bigger tree was the dispatch window, and a
window that stops a call replaces the answer with a timeout.

## AFTER — the binary of the branch, the walk answers to the bound

`after.json` (host quiet) — cold 3,718 s, `coverage=partial`, 50 000 files
read, and the answer names the bound that stopped it:

```json
"skipped_files": [{"path": "<walk>", "reason": "the file budget (50000) was exhausted"}]
```

`after-contended-host.json` (same branch, host busy) — cold 10,088 s,
`coverage=partial`, 23 946 files read, the same reason. The time side of the
bound and the file side of it both stop the walk, and the answer says which
one did.

Both arms answer: `answered=true`, no timeout, in every run.

## What the answer no longer claims

The bound is declared by the layer that does the work
(`SEARCH_CONTENT_BUDGET` in
`crates/cognicode-core/src/application/services/file_operations/search_content.rs`),
read through the interface (`work_budget::declared_budget`) and published in
the catalogue (`work_budget_ms` 10000, `work_budget_files` 50000). A search
that was cut answers `partial` with the hole it left, and never `complete`:
the coverage of the answer is the coverage of the walk that produced it.

## Limitations

- The corpus is synthetic: many small files. Its size in bytes (3,2 MB) is
  above the index threshold, and its shape is the one the file side of the
  bound exists for.
- The numbers are from one host and one corpus, measured once per arm. The
  wall time of the cold run moves with the load of the host (see the two
  AFTER files); the coverage status does not.
- The corpus is not committed: 50 001 files do not belong in the history. The
  two measurements are committed here, and the command that produced them is
  in the instrument.
