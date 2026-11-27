# Storage layout

All authoritative data lives under the private global directory (default `~/.graphit`, see
[Core](core-and-filesystem.md#paths)), keyed by project ULID — never by checkout path. A checkout
only holds identity, shareable configuration and the sources being indexed.

## Global directory

```text
<global>/
├── config.json, .config.json.lock         global settings and githooks
├── auth.json, .auth.json.lock             providers, profiles, credentials (private, 0600)
├── project-inventory.json                 known projects, versions, checkouts
├── daemon.pid, daemon-start.lock          daemon singleton / launcher serialization
├── service-install.lock                   OS service install/uninstall
├── services/                              generated systemd/launchd/Task Scheduler definitions
├── daemon/
│   ├── mcp.key, mcp.owner.lock            runtime bearer secret and its owner lock
│   └── mcp.json                           discovery: {pid, address} of the listener
├── projects/<project-id>/
│   ├── ast/source.lance                   one row per file: path, full source text
│   ├── ast/corpus.lance                   searchable entities + nullable embeddings
│   ├── ast/live/<version-key>/graph/      Icebug graph: icebug.json + shards/ (per version)
│   ├── knowledge/index.lance              compiled documents + nullable embeddings
│   ├── memory/index.lance                 PROJECT memory records and history
│   ├── task/index.lance                   sessions, tasks, comments, history
│   ├── hub.json, .hub.json.lock           installed Hub artifacts for this project
│   └── artifact-store.json                files Graphit wrote into the checkout
├── users/<namespace>/runtime/memory/index.lance   USER memory (per verified identity)
├── runtime/                               installation artifacts (installed contexts, native
│   ├── native-instructions/               instructions, model artifacts) with their own
│   ├── models/                            artifact-store.json
│   └── <distribution-version>/            per-version runtime assets (e.g. ast/queries)
├── ast/queries/                           user-level AST profile overrides
├── rules/                                 user-level instruction overrides
├── models/                                downloaded GGUF model files
├── cache/scip/<family>/, cache/scip/images/<sha256>/   SCIP indexer caches
└── tmp/                                   verified model snapshots held by the model server
```

`<version-key>` is the hex SHA-256 of `("ast-icebug-file-1", project_id, version)`. The live
graph is the only per-version directory; every Lance dataset is a single dataset per
project/module with one native branch per version.

## Checkout

```text
<checkout>/
├── .graphit/
│   ├── project.json          identity, settings, githooks (committed)
│   ├── .project.json.lock    generated, ignored
│   ├── rules/                project instruction overrides
│   └── ast/queries/          project AST profile overrides (config ast.queries_dir)
├── .astignore                AST exclusions (gitignore syntax)
├── .wikiignore               Knowledge exclusions
└── .claude/, .codex/, .agents/, ...   host files installed by `graphit sync` / Hub
```

## Lance datasets

`graphit-data` wraps Lance 14 (`lance_module_store.rs`, `lance_branch_store.rs`).

| Dataset | Rows | Defined in |
|---|---|---|
| `ast/source.lance` | `path`, `source` (BTree index `path_source`) | `graphit-ast/src/indexed_source.rs` |
| `ast/corpus.lance` | one row per entity: identity, name, kind, path, language, line/byte extent, content, NN projection, vector | `graphit-ast/src/corpus.rs`, `entity_search.rs`, `native_nn.rs` |
| `knowledge/index.lance` | one row per document (18 columns + vector columns) | `graphit-data/src/knowledge_index.rs` |
| `memory/index.lance` | heads, creations, revisions, references, embeddings (`kind` discriminator) | `graphit-records/src/memory_store/rows.rs` |
| `task/index.lance` | tasks, sessions, events, comments, embeddings (`kind` discriminator) | `graphit-records/src/task_store/rows.rs` |

Schemas carry identifying metadata (`graphit.module`, format strings such as
`graphit.ast.corpus.format=ast-corpus-1`). Column details are in [AST](ast-pipeline.md),
[Knowledge](knowledge.md) and [Records](records.md).

### Versions are Lance branches

`LanceBranchStore` opens one dataset and selects the branch for the current project version
(`VersionContext::lance_branch()`):

- The default version uses the default branch.
- A version with no branch yet reads the default head as an **inherited, read-only snapshot**;
  the first write materializes the branch (`materialize()`), sharing existing fragments.
- Writes are `MergeInsert` (`prepare_merge`) or path-scoped replace
  (`prepare_replace_paths_stream`), committed with a base-version compare-and-swap and no
  automatic retry.
- Git commits become immutable Lance tags `git-<oid>` on the Task and Memory datasets (see
  [Records](records.md#git-records)).

`LanceModuleStore` handles whole-dataset create/replace with a serializable `RecoveryKey`
(dataset URI, base version, transaction id) so an interrupted commit can be resolved as applied
or conflicted; it also provides snapshots and native deep clone for export.

### Text first, vectors later

Searchable rows (AST entities, Knowledge documents, Task/Memory records) are published with
their text immediately; embeddings are attached afterwards by background jobs.

- A dataset starts with no vector column. When the first real model is admitted, nullable
  columns (fingerprint, vector id, recipe, role, `vector FixedSizeList<Float32, dims>`) are added
  through Lance schema evolution (`lance_branch_store/vector.rs`) without rewriting data.
- Each vector carries its model identity (vector id, dimensions, model id/revision) and an
  input fingerprint. A vector is attached only if the row's identity and fingerprint still
  match, so an edit can never resurrect a stale vector. Unchanged inputs keep their vectors.
- Semantic queries only use compatible vectors; rows without vectors remain covered by
  full-text search. Changing the model invalidates only incompatible vectors.

### Indexes and maintenance

| Dataset | Indexes |
|---|---|
| AST corpus | inverted FTS `name_code_fts`, `content_code_fts` (code tokenizer); BTree `path_entity`, `uid_entity`, `data_key_entity`; vector `entity_vector` (IVF_FLAT, 1 partition, cosine) |
| Knowledge | FTS on `title`, `body`; vector `knowledge_document_vector` (IVF_FLAT, cosine) |
| Task | JSON FTS over the derived `public_search` column |
| Memory | JSON FTS `memory-json-content-v1` over `payload` |

New fragments are searched by Lance's scan of unindexed data until maintenance folds them in.
The AST producer runs compaction and grouped index optimization in batches
(`AST_INDEX_BATCH = 32`, `SEGMENT_ROWS = 65 536`) under an exclusive `.graphit-corpus.lock`,
and reclaims old versions only through Lance APIs — never by deleting files directly. Branch
heads, `git-*` tags and snapshots held by readers constrain reclamation.

## Remote storage (S3)

When the active provider enables S3 (Broker discovery or a Local provider with an `s3` location),
Task, Memory and installed/published contexts open Lance datasets directly at an `s3://` URI
with short-lived credentials. There is no local mirror and no upload queue; an S3 or STS failure
is an error, not a fallback to local storage.

`graphit-data/src/native_storage_uri.rs` builds `s3://<bucket>/[<prefix>/]<root>`:

| Root | Content |
|---|---|
| `v1/projects/<id>/corpora/{task,memory,knowledge,ast}` | project datasets |
| `v1/installations/<inst>/users/<ns>/corpora/memory` | USER memory |
| `v1/projects/<id>/hub/{metadata,events}` | project Hub metadata |
| `v1/projects/<id>/registry/...`, `v1/projects/<id>/artifacts/...` | published artifacts (see [Hub](hub.md#remote-layout)) |
| `v1/hub/global/{registry,rules}` | installation-wide registry and rules |

Credentials come from the Broker STS endpoint (`scope: project|user`, see
[Auth](auth-and-broker.md)) or from local/AWS-chain credentials. Credential lifetime and snapshot
freshness are independent: a new read sees the latest commit, an open reader keeps its snapshot.

## Lifecycle

- `graphit init` creates `.graphit/project.json`; the first daemon pass creates the project's
  global directory lazily.
- `graphit remove` removes the project document and its integrations from a checkout (or
  withdraws one agent host). `graphit uninstall` removes the user installation; it only deletes
  data directories it recorded as its own in `installation-data-ownership.json`
  (`ast cache daemon models projects runtime services users`, see `graphit-app/src/lifecycle.rs`).
- There is no migration layer for older layouts; a layout change is a one-time relocation.
