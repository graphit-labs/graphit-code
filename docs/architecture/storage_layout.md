# Storage layout

All data lives under the private global directory (default `~/.graphit`; `--global-dir` or
`GRAPHIT_GLOBAL_DIR` move it), keyed by project ULID, never by checkout path. A checkout only holds
its identity, shareable configuration and the sources being indexed.

## Global directory

```text
<global>/
├── config.json                      global settings and githooks
├── auth.json                        providers, profiles, credentials (private, 0600)
├── project-inventory.json           known projects, versions and checkouts
├── daemon.pid, daemon/mcp.key, daemon/mcp.json   daemon singleton, runtime key, listener address
├── services/                        generated systemd / launchd / Task Scheduler definitions
├── projects/<project-id>/
│   ├── ast/source.lance             one row per file: path and source text
│   ├── ast/corpus.lance             searchable code entities (+ vectors)
│   ├── ast/live/<version-key>/graph/   code graph: icebug.json + Parquet shards, per version
│   ├── knowledge/index.lance        compiled documents (+ vectors)
│   ├── memory/index.lance           project memory
│   ├── task/index.lance             sessions and tasks
│   ├── hub.json                     installed Hub artifacts
│   └── artifact-store.json          files Graphit wrote into the checkout, with hashes
├── users/<namespace>/runtime/memory/index.lance   user memory
├── runtime/                         installed contexts, instructions and model artifacts
├── ast/queries/, rules/             user-level profile and instruction overrides
├── models/                          downloaded GGUF files
└── cache/scip/                      SCIP indexer caches
```

The checkout holds `.graphit/project.json` (identity, settings, githooks), `.graphit/rules/`,
`.graphit/ast/queries/`, `.astignore`, `.wikiignore` and the agent files written by `graphit sync`.

## Projects and versions

`.graphit/project.json` carries the project ULID, generated once by `graphit init`. Moving or
cloning a checkout keeps its data; every checkout and worktree of a project shares it.

Each checkout selects a **project version** (`graphit-core` `version_context.rs`): the branch name
on a branch, `git:<commit>` when detached, `main` outside Git (`--project-version` overrides it).
Every Lance dataset is one dataset per project and module with one branch per version. A version
without its own branch reads the default branch as a read-only snapshot; its first write creates
the branch, sharing existing data. Only the code graph has a directory per version.

## Lance datasets

`graphit-data` wraps Lance (`lance_module_store.rs`, `lance_branch_store.rs`).

| Dataset | Rows | Full-text index |
|---|---|---|
| `ast/source.lance` | path, source | — |
| `ast/corpus.lance` | one row per entity: name, kind, path, language, lines, content | `name`, `content` (code tokenizer) |
| `knowledge/index.lance` | one row per document: slug, title, body, source path, links, staleness | `title`, `body` |
| `task/index.lance` | heads, events, comments ([Records](records.md)) | derived `public_search` |
| `memory/index.lance` | heads, revisions, references ([Records](records.md)) | `payload` |

**Text first, vectors later.** Rows are published with their text immediately; embeddings are
attached afterwards by background jobs. Vector columns are added to a dataset when the first
model is admitted. Each vector carries its model identity and an input fingerprint and is attached
only if the row still matches, so an edit never resurrects a stale vector and unchanged rows keep
theirs. Semantic search uses compatible vectors only; rows without one stay reachable by
full-text search. Hybrid search fuses both with reciprocal rank fusion (k = 60).

## Code graph

The code graph is stored as immutable Parquet files plus a JSON manifest (the "Icebug" format,
`graphit-data` `graph_writer.rs`, `manifest.rs`): one node file per label, CSR edge files per
relationship, and `icebug.json` listing them. Indexing republishes one file at a time and swaps
the manifest atomically, so a file is queryable as soon as it is processed. The indexer's
per-file catalogue (each source file's hash, compiler, node rows and edges) is not in the
manifest: it is split into up to 256 bucket files beside the shards, by the first byte of the
file path's SHA-256, and the manifest's `live` object names each bucket with its entry count
and SHA-256. A republish rewrites only the buckets whose entries changed, so readers parse a
manifest of the node and edge files alone, and an edit writes a few kilobytes of catalogue
instead of the whole catalogue. The indexer's lookup index (entity row addresses, SCIP and
oracle definitions and references, and edge targets by file) is a SQLite file,
`writer/locators.sqlite`, stamped with the SHA-256 of the manifest it describes: each
republish moves the stamp in the same transaction that records its changes, so reopening the
graph reuses the index, and a stamp for any other manifest (an interrupted write, a copied or
restored graph, an unreadable file) rebuilds it from the catalogue. A Hub release or native package of the code graph is not this
directory: publishing writes a consolidated export (one node table per label, the relationship
files, `index.scip`, `source.lance` and `corpus.lance`) whose manifest has no `live` object, so
neither the catalogue nor its buckets leave the machine that indexes. Cypher queries run on
an in-memory Ladybug database that mounts these files as external tables
(`graphit-ast` `icebug_query.rs`); no graph database file is persisted for queries.

## Remote storage (S3)

When the active provider enables S3 (a Broker that offers storage, or a local provider with an
`s3` location), Task, Memory and Hub contexts open their Lance datasets directly at `s3://` URIs
with short-lived credentials. There is no local mirror; an S3 error is an error, not a fallback.

| Root (under `s3://<bucket>/[<prefix>/]`) | Content |
|---|---|
| `v1/projects/<id>/corpora/{task,memory,knowledge,ast}` | project datasets |
| `v1/installations/<inst>/users/<ns>/corpora/memory` | user memory |
| `v1/projects/<id>/registry/<type>/…` | Hub catalog of one producer |
| `v1/projects/<id>/artifacts/<type>/<id>/<version>/<sha256>/` | immutable Hub releases |
| `v1/projects/<id>/hub/metadata/project.json` | producer metadata |

Publishing uploads to a staging prefix, copies to the release prefix (never overwritten) and then
updates the catalog. Remote code and docs contexts are mounted with range reads, without
downloading them.

## Native packages

A native package is a ZIP whose first entry is `package.json`
(`{"format":"graphit-native-package","v":1,"kind":"ast"|"knowledge"}`) followed by the payload:
the graph files, `source.lance` and `corpus.lance` for AST, or `index.lance` for Knowledge.
`graphit ast export`, `graphit knowledge export` and `graphit package …` produce and install
them; installed contexts are read in place.

## Lifecycle

`graphit init` creates `.graphit/project.json`; the daemon creates the project's global directory
on first use. `graphit remove` removes the project document and integrations from a checkout.
`graphit uninstall` deletes only the data directories it recorded as its own
(`installation-data-ownership.json`). There is no migration layer for older layouts.
