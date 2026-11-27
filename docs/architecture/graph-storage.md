# Graph storage (Icebug) and Cypher queries

The AST code graph is stored as immutable Parquet files plus a JSON manifest — the "Icebug"
format — and queried with Cypher by an in-memory [Ladybug](https://ladybugdb.com/)
database that mounts those files as external tables. No `.lbug` database file is ever persisted.

Owners: writer and manifest in `graphit-data` (`graph_writer.rs`, `manifest.rs`, `parquet.rs`,
`neighborhood.rs`, `remote_graph.rs`); live per-file publication and the query bridge in
`graphit-ast` (`live_graph/`, `icebug_query.rs`, `native/icebug_query.cpp`).

## Files

A graph directory contains:

| File | Content |
|---|---|
| `icebug.json` | manifest (below) |
| `schema.cypher` | `CREATE NODE TABLE ... PRIMARY KEY(entity_key)` and `CREATE REL TABLE GROUP ... (FROM a TO b, ..., uid STRING)` |
| `nodes-<i>.parquet` | node rows of one label; primary key `entity_key`; columns STRING/INT64/BOOL (+UINT64 structural) |
| `edges-<i>.indices` | CSR column file: `target UINT64`, `uid STRING`, sorted by `(source_row, target_row, uid)` |
| `edges-<i>.indptr` | CSR row pointers: one `ptr UINT64` column, `rows + 1` entries, one row group |

Parquet files use ZSTD; node row groups hold at most 1 024 records (≈ 8 MiB input target).
The batch writer (`GraphWriter`) spools nodes as JSONL and sorts edges through a temporary
SQLite database before emitting CSR.

### Manifest

`manifest.rs` (strict, unknown fields rejected):

```text
{ manifest_version: 3, format: "icebug-canonical", storage: "direct-parquet", finished: true,
  relation_uids: true,
  invariants: { indptr_row_groups: 1, self_loops: "forward-once" },
  node_tables: [ { label, primary_key, rows, columns: [{name, type}],
                   shards: [{file, row_base, row_offset, rows}], lang_counts: [{lang, rows}] } ],
  relationships: [ { type, members: [Member], reverse_members: [Member] } ],
  live: { namespace, schema, next_rows, files, externals }?    // only in live graphs }

Member = { from, to, table, indices, indptr, indices_row_offset, indptr_row_offset,
           source_row_base, source_rows, target_row_base, target_rows, rows }
```

Paths are relative POSIX paths (`..`, `:`, `\`, NUL rejected); each physical file has one role
and physical ranges may not overlap. Logical node ranges (`row_base`) are independent of the
physical file and row offset, so several logical slices can share a physical file.

## Live graph: per-file publication

The project's working graph lives at `<global>/projects/<id>/ast/live/<version-key>/graph/`:

```text
graph/icebug.json
graph/shards/<2-hex bucket>/file-XXXX/
    nodes-*.parquet  edges-*.indices  edges-*.indptr  facts.parquet  schema.cypher  empty-*.parquet
```

- Each source **FILE** owns a shard directory (bucket = first byte of SHA-256 of the directory
  name). `facts.parquet` holds that file's private facts as JSON — parser/SCIP edges,
  definitions, references, pending compiler work — used for re-resolution, never mounted as
  public tables.
- `LiveGraph::replace_file` writes the new shard and atomically swaps `icebug.json` (temp file,
  `sync_all`, rename). Unrelated shards are untouched. The manifest's `live` catalog tracks the
  file map, per-label `next_rows` and external symbols.
- Lookup indexes needed during publication are rebuilt in a temporary SQLite
  (`locators.sqlite`) outside the graph and discarded.
- Maintenance (`live_graph/maintenance.rs`) consolidates many small FILE shards into shared
  physical files in batches and collects unreferenced files only when the last batch finishes.
  Readers hold a publication guard (`with_graph`) that maintenance waits on.

Exported/installed graphs use the same format: `graph.icebug/` (local package) or `graph/`
(S3 release), next to `source.lance` and `corpus.lance` (see [Hub](hub.md)).

## Cypher query path

```mermaid
flowchart LR
    Q[graphit_ast_query / graphit ast query] --> LG[LiveGraph::query]
    LG -- captures shards under publication guard --> IQ[icebug_query::execute]
    IQ -- cxx bridge --> CPP[icebug_query.cpp]
    CPP --> LB[(Ladybug :memory: database)]
    LB -- ExternalTableHooks --> IO[GraphIo: read_at on captured Parquet files]
```

- Ladybug is the official crates.io `lbug` 0.22.1, built statically by `cargo xtask` (see
  [native dependencies](../development/native-dependencies.md)). Graphit's C++ adapter is compiled
  by `crates/graphit-ast/icebug_query_build.rs` (C++20) against the same headers.
- The adapter opens `Database(":memory:")` (no default hash index), registers
  `ExternalTableHooks`, and declares each node table / rel group with
  `WITH(storage='graphit-captured://...', format='lance')`. The hooks serve node rows and CSR
  directly from the captured Parquet files through Rust callbacks (`GraphIo`).
- Queries must be a single read-only statement: no updates, no external data, no procedure
  calls; execution runs inside `BEGIN TRANSACTION READ ONLY`.
- `QueryOptions` bound buffer pool, threads, rows, bytes and traversal depth; a `QuerySignal`
  carries cancellation and deadline into the native engine.
- `QueryCatalog` keeps one database per compatible schema across calls; each call rebinds its
  own file capture.
- Remote graphs (`RemoteIcebugGraph`) use the same engine over S3 range reads with ETag/version
  preconditions and a manifest digest check.

`schema`, `sample` and `neighborhood` operations bypass Ladybug and read Parquet/CSR directly
(`graphit-data/src/neighborhood.rs`: bounded forward/reverse CSR traversal with keyset cursors).

## Identities

`graphit-data/src/code_identity.rs` defines stable identities used as keys across the graph and
corpus:

- `CodeFileId` — SHA-256 over length-prefixed logical path components.
- `CodeUid`, primary keys, reference and relation ids — 48 bytes (16-byte file hint +
  32-byte SHA-256), rendered as `u1:` / `k1:` / `o1:` / `r1:` + base64url (67 chars).
- Declarations hash the sorted global SCIP symbols plus kind and ordinal when available, or a
  logical fallback (language, kind, owners, name, declared type, ordinal).
