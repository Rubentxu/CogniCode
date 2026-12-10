-- Retention note (CGH-218): this schema file is retained as schema
-- history. No code in this tree loads it (the `postgres_repository.rs`
-- `include_str!` consumer named below no longer exists here, and no other
-- reference was found; verified by grep for CGH-218). The repository has
-- no migration-removal policy; the governing principle for these files is
-- that migrations are history, so it is kept with this justification
-- rather than deleted.
--
-- PostgreSQL schema for cognicode-core's `symbols` and `call_edges`
-- query tables.
--
-- Strategy commitment: raw SQL loaded via `include_str!` in
-- `postgres_repository.rs`. We are intentionally NOT adopting
-- `refinery` / `sqlx-cli` for this 2-table slice. Switch to a
-- migration framework once the table count exceeds 3.
--
-- The DDL is column-for-column compatible with the pre-cleanup SQLite
-- `symbols` and `call_edges` tables (defined in the workspace-internal
-- persistence layer that was retired during the Graph Intelligence v2
-- cleanup) so that query projections are portable between backends. The
-- `call_edges` column `dependency_type` (NOT `dep_type`) is the canonical
-- name shared with the legacy SQLite v2 schema.

CREATE TABLE IF NOT EXISTS symbols (
    id          SERIAL PRIMARY KEY,
    file_path   TEXT NOT NULL,
    name        TEXT NOT NULL,
    kind        TEXT,
    line        INTEGER,
    "column"    INTEGER,
    complexity  INTEGER
);

-- Call edges between symbols. Column-for-column parity with the
-- SQLite v2 `call_edges` table: `caller_id`, `caller_name`,
-- `callee_id`, `callee_name`, `dependency_type`, `provenance`,
-- `confidence`. The pair `(caller_id, callee_id, dependency_type)`
-- identifies an edge; the per-edge `provenance` and `confidence`
-- columns are required (defaulted to `Extracted` / `1.0` for
-- freshly-inserted rows that omit them). The denormalized
-- `caller_name` / `callee_name` columns are kept for fast lookups
-- without a join.
CREATE TABLE IF NOT EXISTS call_edges (
    id              SERIAL PRIMARY KEY,
    caller_id       TEXT NOT NULL,
    caller_name     TEXT NOT NULL,
    callee_id       TEXT NOT NULL,
    callee_name     TEXT NOT NULL,
    dependency_type TEXT NOT NULL,
    provenance      TEXT NOT NULL DEFAULT 'Extracted',
    confidence      REAL NOT NULL DEFAULT 1.0
);


-- Named views: user-saved projections of the graph, addressed by
-- `(workspace_id, owner, name)`. The unique index prevents two
-- saves of the same name within the same scope (the spec's
-- "named_view_already_exists" error contract). The DDL is purely
-- additive — no ALTER on existing tables.
CREATE TABLE IF NOT EXISTS named_views (
    id            UUID PRIMARY KEY,
    workspace_id  TEXT NOT NULL,
    owner         TEXT NOT NULL,
    name          TEXT NOT NULL,
    description   TEXT,
    level         TEXT NOT NULL,
    lens          TEXT NOT NULL,
    focus_node    TEXT NOT NULL,
    max_depth     INTEGER NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_pg_named_views_scope
    ON named_views (workspace_id, owner, name);

-- ViewSpec persistence table — Phase 2 of the Moldable View Runtime (ADR-008).
-- Co-exists with `named_views` in v1; each table is independent.
-- The unique index on `(workspace_id, owner, title)` prevents duplicate saved views.
CREATE TABLE IF NOT EXISTS view_specs (
    id              TEXT NOT NULL,
    workspace_id    TEXT NOT NULL,
    owner          TEXT NOT NULL,
    title          TEXT NOT NULL,
    applies_to     TEXT NOT NULL,
    view_kind      TEXT NOT NULL,
    data_source    TEXT NOT NULL,
    transform      TEXT,
    renderer_kind  TEXT NOT NULL,
    props          TEXT NOT NULL DEFAULT '{}',
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Provenance and applicability (viewspec-context-metadata-v1):
    seed_object_id TEXT,
    seed_view_id   TEXT,
    applies_when   TEXT,

    PRIMARY KEY (id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_view_specs_scope_title
    ON view_specs (workspace_id, owner, title);

CREATE INDEX IF NOT EXISTS idx_view_specs_scope
    ON view_specs (workspace_id, owner);

-- Exploration sessions persistence table — ADR-045 Phase 2.
-- Replaces the in-memory HashMap with a durable Postgres table so
-- saved explorations survive server restarts. The `events` and `panes`
-- columns are JSONB for ergonomic PG + serde_json round-tripping.
CREATE TABLE IF NOT EXISTS exploration_sessions (
    id              TEXT NOT NULL,
    workspace_id    TEXT NOT NULL,
    events          JSONB NOT NULL,
    navigation_mode TEXT NOT NULL,
    panes           JSONB NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (id)
);

CREATE INDEX IF NOT EXISTS idx_exploration_sessions_workspace
    ON exploration_sessions (workspace_id);

-- ----------------------------------------------------------------------------
-- Multimodal (Generic Graph Layer) tables — `graph_nodes` + `graph_edges`.
-- The DDL lives in `m0009_graph_nodes_edges.sql`; see that file's header
-- for the full design notes. It used to be applied only when the
-- `multimodal` Cargo feature was enabled: that feature was retired in
-- CGH-212.04.02 and the graph vocabulary it gated is now always present,
-- so no feature gate remains to describe here. This block is listed for
-- documentation purposes only — nothing in this tree loads this file
-- (see the retention note at the top of it).
-- ----------------------------------------------------------------------------
