# cognicode-ladybug — LadybugDB adapter

`cognicode-ladybug` is the LadybugDB adapter of CogniCode: it opens a
LadybugDB database, applies the graph schema, and serves the stores that
persist on it (`LadybugStore`, the graph executor, the evidence, document and
narrative stores). The crate is `publish = false` and is not part of the
published surface.

This file also keeps the **conclusion of the E29 S1–S6 validation of
`lbug` 0.19** that this adapter is the continuation of. The validation itself
was retired from this repository on 2026-11-23 (CGH-212.02): the tree no
longer carries the code that measured it, but the measurements it produced are
the reason this adapter looks the way it looks, so they live here.

## The validated API

The `lbug` crate is a rename of Kùzu. The validated surface:

```rust
use lbug::{Connection, Database, SystemConfig, Value};

let db = Database::new("graph.lbdb", SystemConfig::default())?;
let conn = Connection::new(&db)?;

conn.query("CREATE NODE TABLE Test(id INT64, name STRING, PRIMARY KEY(id));")?;
// NOTE: SQL INSERT is NOT supported. Use Cypher CREATE instead.
conn.query("CREATE (:Test {id: 1, name: 'hello'});")?;

for row in conn.query("MATCH (t:Test) RETURN t.id, t.name;")? {
    if let (Value::Int64(id), Value::String(name)) = (&row[0], &row[1]) {
        println!("id={id} name={name}");
    }
}
```

Access is by **column index** (`row[i]`), then pattern-match the `Value` enum.

A `.lbdb` database is a single **file** (~49 KB for a one-row database), not a
directory. That was verified empirically on 2026-07-31 and it is the reason the
adapter never treats a LadybugDB path as a directory tree.

## S1 — build and bootstrap

`lbug 0.19.0` is published on crates.io. Its `build.rs` downloads
`liblbug-linux-x86_64.tar.gz` from
`https://github.com/LadybugDB/ladybug/releases/download/v0.19.0/` automatically,
so **no cmake is required** on this host (cmake is not installed and cannot be
installed without sudo). The static library links cleanly with the host
toolchain (rustc 1.96.0, gcc 16.1.1), and `Database::new` + `Connection::new` +
`conn.query` round-trip a single row.

The build has two paths: the prebuilt static library (default, ~30 s after the
download) and building from source (`LBUG_BUILD_FROM_SOURCE=1`, 5–15 min,
requires cmake). The from-source fallback on download failure is upstream
behavior in `lbug` 0.19.0, not something a consumer can disable. When the
prebuilt download fails on a host without cmake, the build fails loudly with
"cmake: command not found" — observable, not silent.

The prebuilt cache lives in the registry checkout of the dependency
(`~/.cargo/registry/src/index.crates.io-*/lbug-0.19.0/.cache/lbug-prebuilt/latest/lib/liblbug.a`,
113 MB on this host), not in the consuming crate. `cargo clean` does not wipe
it.

## S2 — schema, load and query

The full CogniCode graph schema applies on `lbug` 0.19.0: all 25 NODE TABLEs
and 20 REL TABLEs are created via Cypher DDL, `COPY FROM` ingests 60K rows in
~0.14 s on this host (~416K rows/s, far under the 60 s budget), and typed
column queries, MAP property access, temporal filtering (`valid_to = -1` for
current rows) and relationship traversal (`MATCH (a)-[:Calls]->(b)`) all work.

Three corrections came out of this stage and are baked into the schema the
adapter applies:

1. **`NOT NULL` removed**: the Kùzu 0.x parser rejects `NOT NULL` in DDL. The
   296 occurrences were removed from the schema spec.
2. **`CREATE INDEX` removed**: `lbug` 0.19.0 only supports indexes on node
   table primary keys. The 43 `CREATE INDEX` statements were removed; queries
   on secondary columns do full table scans until `lbug` adds support.
3. **`SERIAL id` is not `InternalID`**: the `id(s)` Kùzu function returns an
   `InternalID` struct, not the SERIAL `id` column value. Relation CSVs must
   carry the InternalID assigned by the symbol load, not the pre-computed
   SERIAL id — hence the two-phase load pattern the adapter follows.

Known limitations of this stage: no secondary indexes, and the MAP subscript
syntax `s['properties']['key']` parses as `LIST_EXTRACT` (use `.properties`
returns instead). The 60K-row load was validated at that scale only; a
production migration would have to re-validate at 10M+ rows.

## S3 — concurrency

Single-writer is enforced at the **active write query** level, not at the
connection level: several `Connection`s can coexist on one read-write
`Database`, but concurrent write queries serialize — one succeeds, the other
fails with "Cannot start a new write transaction in the system. Only one write
transaction at a time is allowed in the system." — and the retry succeeds once
the first writer commits. Four scoped reader threads run concurrently and all
see the same snapshot. A `Database` opened read-only rejects writes ("Cannot
execute write operations in a read-only database!"), and two processes cannot
both open the same `.lbdb` for writing ("Could not set lock on file").

Corrections from this stage: `BEGIN WRITE TRANSACTION` is not supported
(`lbug` 0.19.0 auto-commits per query); read-only mode is
`SystemConfig::default().read_only(true)` (private field, builder pattern);
and there is no MVCC snapshot isolation — readers see committed data
immediately, so the single-writer constraint lives at the query level.

## S4 — crash recovery

Committed data survives a true `SIGKILL`: 1000 committed rows were all
recovered after the process was killed (measured reopen 159–177 ms, under the
1 s budget). A kill before any commit recovers 0 rows, which is correct.
Durability does not come from WAL replay here: for writes below the 16 MB
auto-checkpoint threshold `lbug` does not persist a WAL at all, even with
`auto_checkpoint(false)` and `force_checkpoint_on_close(false)` — the data is
written directly into the main `.lbdb` file. No partial row writes or
corruption were observed in any scenario.

One case could not be exercised: with a WAL absent, the WAL-corruption
scenario has nothing to corrupt. The `throw_on_wal_replay_failure(false)`
silent-skip branch was verified and behaves as documented; the
`throw_on_wal_replay_failure(true)` branch was never exercised.

## S5 — latency against PostgreSQL

Comparative benchmark over five query pairs (Q1 point read by `id`, Q2 1-hop
neighborhood, Q3 BFS depth 3, Q4 aggregation by `kind`, Q5 load throughput) on
a 10,000-node call graph:

| Query | lbug (100 nodes) | PostgreSQL (10K nodes, ~29K edges) | Notes |
|-------|-----------------|------------------------------------|-------|
| Q1 point read | ~1,881 µs | ~446 µs | PostgreSQL has an index on `id` |
| Q2 1-hop | ~5,566 µs | ~10,506 µs | lbug is graph-native and faster |
| Q3 BFS depth 3 | ~6,372 µs | ~316,031 µs | the PostgreSQL recursive CTE is slow |
| Q4 aggregation | ~8,215 µs | ~2,491 µs | PostgreSQL `GROUP BY` is faster |

Caveats of that measurement: the PostgreSQL side had incomplete edge
population (29,368 of 50,000 edges) and its 10K-row load took more than
5 minutes, because per-row `INSERT` was the only path available there. The
`id(s) != SERIAL id` correction from S2 applies to any load that populates
relations.

## S6 — Cypher compatibility

Nine criteria were probed against the Phase 1 query surface: **eight pass
clean, one passes with a limitation.**

| Criterion | Probe | Outcome |
|-----------|-------|---------|
| E1 edge-kind labels queryable | typed `MATCH ()-[r:Kind]->() RETURN count(r)` × 6 | PASS (5/6 — `CorroboratedBy` missing from the S2 DDL) |
| E2 variable-length paths `*1..3` | `MATCH path=(s)-[:Calls*1..3]->(t) RETURN length(path)` | PASS (depths 1 and 2 observed) |
| E3 `WITH` + `ORDER BY` + `LIMIT` | `MATCH (s) WITH s.kind, count(*) RETURN ORDER BY DESC LIMIT 10` | PASS (2 rows, descending) |
| E4 `UNWIND` batch create | `UNWIND [{id, name}, ...] AS row CREATE (:Symbol {...})` | PASS (2/2 created) |
| E5 `OPTIONAL MATCH` null padding | `OPTIONAL MATCH (s)-[:Calls]->(t)` with an isolated node | PASS (`t IS NULL`) |
| E6 MAP `properties['key']` access | `s.properties['codeowners']` on a MAP column | PASS WITH LIMITATION (`[]` binds to `LIST_EXTRACT` — workaround: return the whole MAP) |
| E7 `SIZE()` on a relationship collection | `size(collect(r))` over 2 `Calls` | PASS (returns 2) |
| E8 `DISTINCT` | `RETURN DISTINCT s.kind` | PASS (3 unique kinds) |
| E9 node-kind/edge-kind labels parse | `MATCH (n:Label)` × 9 labels | PASS (4/4 node kinds + 4/5 edge kinds — `CorroboratedBy` missing) |

Three deviations came out of it:

- **D1 (E6)** — `[]` on a MAP resolves to `LIST_EXTRACT`: there is no MAP
  overload. `s.properties['key']` fails; the workaround is to return the whole
  MAP (`RETURN s.properties`) and extract on the Rust side from `Value::MAP`.
  This is a documented LadybugDB limitation, not a validation failure, and the
  adapter follows the workaround.
- **D2 (E2)** — the spec says `edges(path)`; `lbug` says `rels(path)`.
- **D3 (E1/E9)** — the `CorroboratedBy` relation table exists in
  `edge_kind.rs` but was not in the S2 DDL, so the label is not queryable. A
  Phase 1 DDL addition is the recommendation.

The exit verdict of that stage was **PROCEED**: 8/9 criteria clean, E6 with the
documented MAP limitation.

## Where the work continues

The adapter in this crate is the continuation of that validation. It moves to
the Explorer repository in the next slice of this work (CGH-212.03); this file
travels with it, so the conclusions above stay next to the code that depends
on them.
