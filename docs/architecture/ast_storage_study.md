# AST storage and query engine study

A measurement of how the code graph is stored and queried today, locally (live, incremental)
and on the fly from a Hub release, and a prototype of the same graph as Lance datasets. The
goal set for the graph: disk, memory and network efficient; AST, MCP and API reads in
milliseconds, after incremental updates locally and on the fly from a published release
(which is static per version, so it needs no incremental path).

All numbers come from the graphit-code graph of December 2026 (408,907 nodes, 150,941 edges)
and a debug build unless stated. Latencies on S3 come from a MinIO container on loopback, so
they understate real S3, where every request costs tens of milliseconds: there, the request
count is what matters. The harnesses are part of the repository (see [Reproducing](#reproducing)).

## What is stored today

| Item | Size |
|---|---|
| Tracked sources (2,795 files) | 6.5 MB |
| Installed AST directory (v0.4.0) | 1.5 GB: `corpus.lance` 811 MB, live graph 579 MB, `source.lance` 107 MB |
| Live graph after the persisted lookup index (v0.4.3) | 1.7 GB: `writer/locators.sqlite` 1.18 GB, facts 262 MB, node Parquet 281 MB in 597 files, catalogue 24.7 MB, CSR 6.6 MB; 1,131 files |
| Hub release of the graph (export) | 169 MB in 126 files: 40 node tables, 5 relationship types, 42 CSR members |
| Daemon (v0.4.0, release) | RSS 1.2 GB (1.16 GB anonymous), peak 4.7 GB; binary 389 MB |

Where the bytes go:

- **Ignored directories were indexed.** 274,912 of the 410,079 nodes (67%) come from
  `.claude/worktrees/`, three full copies of the repository that `.git/info/exclude` ignores.
  The measured graph was built by v0.4.0; v0.4.1 stopped the full pass from walking linked
  worktrees, and the ignore scope (`graphit-core` `ignore_rules.rs`) now also reads
  `.git/info/exclude` and `core.excludesFile` and skips linked worktrees in every walk,
  the daemon's watcher included. Much of the
  rest are data files: one JSON fixture and `package-lock.json` alone produce about 6,000
  `Value` nodes each per copy. This inflates every number below about threefold.
- **JSON payload columns dominate the node tables.** In memory, `resolution_outcomes_json` is
  3.5 GB, `metadata_json` 1.1 GB, `scip_symbols_json` 290 MB and `capabilities_json` 80 MB; the
  next column (`path`) is 38 MB. `AstFileObservation` (58 MB of the 169 MB export) carries the
  whole SCIP document of each file, which `index.scip` already ships.
- **Redundancy in the live layout.** The same facts live in the shards' facts Parquet (JSON
  payloads), the node properties, the SQLite lookup index (definitions and references with
  their payloads), the catalogue, and again in `corpus.lance`. Fragmentation adds the rest:
  `Function` alone has 4,753 shard references.

## Query cost today

Local Cypher on the live graph runs on an in-memory Ladybug database that mounts the Parquet
shards: a key lookup without a label takes 3–6 s, a count 0.6–1.5 s, a two-hop traversal
about 5.9 s; a labelled key lookup about 50 ms.

On the fly, `RemoteIcebugGraph` opens a release over the object store and runs the same
engine. Measured over MinIO (requests and bytes counted at the object store):

| Read | Requests | Bytes | Time |
|---|---|---|---|
| open release (serial, per file) | 498 | 3.0 MB | 1.2 s |
| Cypher: count `Function` | 61–123 | 22–24 MB | 210 ms |
| Cypher: definition by key, labelled | 62 | 2.4 MB | 175 ms |
| Cypher: definition by name, labelled | 61 | 22 MB | 240 ms |
| Cypher: definition by key, any label | 722–839 | 160 MB (≈ the release) | 3.3–17 s |
| Cypher: direct callers | 77 | 23 MB | 335 ms |
| Cypher: two-hop impact | 1,541–1,548 | 328 MB (≈ 2× the release) | 6.3 s |
| reach: callers, callees, impact | 65 | 2.1 MB | 140–185 ms |
| reach with an unknown label | 336 | 10 MB | 740–800 ms |

Nothing is cached between queries: the second round reads the same bytes again. With 30 ms
per request on real S3, opening a release alone would take about 15 s.

## Prototype: the graph as Lance datasets

`graphit-data/tests/lance_graph_bench.rs` reads the same release and writes it as two Lance
datasets: `nodes` (one table for every label, the union of their columns plus `label`) and
`edges` (`kind`, `source`, `target` as entity keys), with BTree indexes on `entity_key`,
`name`, `path`, `source` and `target` and bitmap indexes on `label` and `kind`. It then opens
them through a counting object store and runs the same reads. Edge traversal is done with
index lookups (`target IN (…)`), one per depth.

Disk:

| Layout | Size |
|---|---|
| Icebug release (Parquet, zstd) | 169 MB |
| Lance, all columns | 615 MB (nodes 580 MB, edges 35 MB) |
| Lance, all columns, zstd on strings | 606 MB |
| Lance, JSON payloads moved out ("slim") | **145 MB** (nodes 110 MB, edges 35 MB) + details 523 MB |

Lance compresses the large JSON strings far worse than Parquet with zstd, even with zstd field
metadata. The slim layout keeps only what lookups and traversals read; the indexes take 44 MB
of it (`entity_key` 25 MB, because keys are long strings; `target` 10 MB, `source` 6 MB).

Reads over MinIO (slim layout; cold round, then warm with the same dataset handle):

| Read | Requests | Bytes | Time cold / warm |
|---|---|---|---|
| open nodes and edges | 4 | 4 KB | 46 ms |
| count `Function` | 5 / 0 | 81 KB / 0 | 12 / 2.5 ms |
| definition by key (any label) | 6 / 3 | 99 / 3 KB | 10 / 7 ms |
| definition by name (20 rows) | 11 / 3 | 646 / 44 KB | 25 / 11 ms |
| direct callers | 11 / 4 | 387 / 12 KB | 34 / 17 ms |
| impact depth 3 | 6 / 5 | 52 / 19 KB | 28 / 26 ms |

From local disk the same reads take 2–26 ms; local Lance reads bypass the object store, so
they show no requests.

Incremental (local, slim layout): replacing one source file's nodes and edges (delete by
path, append, then add a delta to each index without merging) takes **86 ms** per file and
adds about 0.12 MB per file until maintenance; key lookups stay in tens of milliseconds over
21 fragments. Merging the indexes on every write instead (the default `optimize_indices`)
takes 1.9 s per file and rewrites the indexes each time (+33 MB per file). Compaction, index
merge and version cleanup run as maintenance.

## Alternatives considered

- **Keep Icebug and Ladybug, fix the reader.** Parallel opens, a footer and row-group cache
  keyed by the release digest (a release never changes), and pushing label and key filters
  into Parquet statistics would cut the open and the labelled reads. It does not change the
  unlabelled and multi-hop cases, which scan whole tables because Parquet has no point index,
  and it keeps the live layout's duplication (shards, catalogue, SQLite locators) for local
  incremental writes.
- **Lance for nodes and edges (prototype above).** One format for local live and published
  graphs (a release is a tagged version), point and range reads through scalar indexes, native
  delete/append/compaction for incremental writes, and the object store access, sessions and
  caching Graphit already uses for every other module. Cypher is not built in.
- **lance-graph** (LanceDB): Cypher translated to DataFusion SQL over Lance. At 0.5, optional
  matches and subqueries do not run yet; worth tracking for a Cypher layer, not a base today.
- **DuckDB with DuckPGQ**: a community extension with uncertain version compatibility, and a
  second engine beside DataFusion, which Lance already brings.
- **Apache GraphAr**: still incubating, and its Rust crate is unofficial.
- **LadybugDB on S3** (httpfs): the same engine as today, reading the same files; the cost
  is in the access pattern, not the transport.

## Recommendation

1. **Index only what the checkout tracks** (independent of the engine, largest win here):
   Git's exclude files and linked worktrees are now honoured (see above); still to do is to cap
   or skip data-only files (lockfiles, large JSON fixtures) as structural graph content. On this
   repository that removes about two thirds of the nodes.
2. **Keep payloads out of the hot tables.** Nodes and edges carry only identity, names,
   location and the fields filters use; JSON payloads move to a details table read by key on
   demand (Parquet with zstd compresses them about three times better than Lance), and the
   per-file SCIP document leaves the graph, since `index.scip` ships it.
3. **Store the graph as Lance nodes and edges datasets, locally and in releases.** The same
   layout serves live indexing (delete and append per file, delta indexes, compaction in
   maintenance) and the Hub (a release is a version; reads are 3–12 requests and under 1 MB
   per query instead of 60–1,500 requests and up to 328 MB). It replaces the per-FILE shards,
   the catalogue buckets and the SQLite lookup index, whose row addresses become index
   lookups by `path` and `entity_key`.
4. **Serve the MCP and API reads natively.** Definitions, callers, callees, impact and
   neighbourhood become index lookups and bounded frontier expansions; the reach CSR can stay
   in memory for deep traversals. Cypher (`graphit_ast_query`) becomes a secondary path, either
   through a DataFusion-based layer once one is mature, or Ladybug over a local projection.
   Whether Cypher stays a public tool is a product decision, since agents write it today.

## Migration outline

1. Ignore rules (done: `.git/info/exclude`, `core.excludesFile`, linked worktrees) and a
   data-file policy; reindex. Measure again: every later step gets about three times smaller.
2. Split payload columns out of the node schema into a details table; drop the SCIP document
   from `AstFileObservation`.
3. Add the Lance graph writer beside the Icebug writer behind the format hash (graphs in the
   old format are reindexed, as with every layout change), with the indexing loop doing
   delete/append per FILE and maintenance doing compaction and index merges.
4. Move the AST tools (`graphit_ast_neighborhood`, the definition, reference and impact
   operations, `graphit_search` code hits) to native Lance reads, locally and on the fly.
5. Publish releases as Lance datasets; remove `RemoteIcebugGraph`, the Icebug writer, the
   catalogue buckets and `writer/locators.sqlite`.
6. Decide the Cypher path (DataFusion layer, Ladybug over a projection, or retire the tool)
   and update the agent skills accordingly.

Not measured yet: daemon memory with the Lance layout (Lance keeps index pages in its session
cache, bounded by configuration), release-build latencies, and real S3 latencies.

## Reproducing

The harnesses are ignored tests; both read the release exported from a live graph.

```bash
GRAPHIT_LIVE_BENCH=<live graph directory> GRAPHIT_EXPORT_KEEP=<export directory> \
  cargo xtask cargo test -p graphit-ast --lib live_graph::remote_bench -- --ignored --nocapture
```

```bash
GRAPHIT_EXPORT_BENCH=<export directory> GRAPHIT_BENCH_SLIM=1 \
  cargo xtask cargo test -p graphit-data --test integration lance_graph_bench -- --ignored --nocapture
```

`GRAPHIT_EXPORT_REUSE=<export directory>` measures a kept export without exporting again;
`GRAPHIT_BENCH_S3=<file>` (lines `GT_S3_ENDPOINT`, `GT_S3_KEY`, `GT_S3_SECRET`,
`GT_S3_BUCKET`) reads the Icebug release from `icebug/` in that bucket and writes and reads the
Lance datasets there; `GRAPHIT_BENCH_ZSTD=1` adds zstd field metadata to string columns.
