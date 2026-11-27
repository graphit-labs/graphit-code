# AST pipeline

The AST module turns source files into three artifacts per project version:

1. **Source** — `ast/source.lance`, full text per file, for source reads.
2. **Corpus** — `ast/corpus.lance`, one searchable row per entity (FTS + vectors).
3. **Graph** — Icebug Parquet shards under `ast/live/<version-key>/graph/`, queried with Cypher
   (see [Graph storage](graph-storage.md)).

Parsing lives in `crates/graphit-ast`; orchestration lives in
`crates/graphit-app/src/foreground_ast_sources/` and runs inside the daemon.

## Parsers

| Engine | Where | Languages |
|---|---|---|
| Tree-sitter 0.27 | `tree_sitter_engine.rs`, grammars compiled by `tree_sitter_build.rs` | 41 grammars: bash, c, c_sharp, clojure, cpp, css, dart, dockerfile, elixir, go, graphql, groovy, haskell, hcl, html, java, javascript, json, julia, kotlin, lua, markdown, objc, php, plpgsql, proto, python, r, ruby, rust, scala, sql, svelte, swift, toml, tsx, typescript, vue, xml, yaml, zig |
| ANTLR 4.13.2 (C++ runtime via `cxx`) | `antlr_engine/`, generated parsers in `antlr_engine/cpp/generated/` | Oracle PL/SQL, PostgreSQL, Db2, T-SQL, COBOL-85 |
| SCIP indexers (Docker) | `graphit-app/src/foreground_ast_sources/scip*` | compiler-aware references for Go, TypeScript/JavaScript, Python, Java/Kotlin, C/C++/Objective-C, C#/VB, Rust, Ruby, Dart, PHP |

Tree-sitter grammars are vendored C sources under `crates/graphit-ast/grammars/tree_sitter/`
(Rust and JSON come from their crates). ANTLR grammars (`antlr_engine/grammars/*.g4`) are
pre-generated to C++ and committed; regenerate with `scripts/generate.cmake` and
`-DANTLR_TOOL_JAR=...` (Java 11+). Small helper parsers (`swc` for ECMAScript names, `syn`,
`sqlparser`) only validate or lex identifiers.

Embedded languages are parsed with their own grammar: `<script>`/`<style>` blocks in Vue, Svelte
and HTML, and PL/pgSQL function bodies inside PostgreSQL (`antlr_engine/embedded.rs`). Profiles
declare these through `embedded[]`.

### SCIP

SCIP is the interchange format between parsers and the graph. The generic Tree-sitter/ANTLR path
projects its syntax graph to SCIP documents (`scip_syntax.rs`); compiler-aware indexers produce
SCIP directly:

- Maintained images: `ghcr.io/graphit-labs/graphit-scip-<family>:<ast.scip.version>` (default
  `v1`). Custom images: `ast.scip.parsers = ".ext=image,..."`.
- The daemon runs `docker run` with the checkout mounted read-only at `/source`, a tmpfs
  overlay (`GRAPHIT_SCIP_OVERLAY=1`), a persistent cache mount
  (`<global>/cache/scip/<family>` or `cache/scip/images/<sha256(image)>`), and
  `GRAPHIT_SCIP_TIMEOUT_MS`. The image writes `/output/index.scip`. Pull policy:
  `GRAPHIT_AST_SCIP_PULL_POLICY`.
- `scip_stream.rs` reads documents one protobuf message at a time; `live_graph/scip.rs`
  re-resolves only the files reached by changed symbols. A parser-observed reference becomes a
  typed edge when exactly one SCIP target resolves.

## Profiles

A profile is YAML that maps a grammar's syntax tree to graph entities and relations. 45 stock
profiles live in `crates/graphit-ast/profiles/queries/*.yaml` and are embedded in the binary
(`graphit-app/src/ast_profile_loader.rs`). The decoder is `profiles.rs`; the user-facing schema
is documented in [AST profiles](../reference/ast-profiles.md).

Excerpt of the stock `python.yaml`:

```yaml
language: python
grammar: tree-sitter-python
extensions: [".py"]
target_rules:
  CALLS: { labels: [Function] }
queries:
  - data_key: functions          # entity query (type defaults to entity)
    graph_label: Function
    pattern: '(function_definition name: (identifier) @name)'
  - data_key: calls              # relation query
    type: relation
    relation_type: CALLS
    pattern: '(call function: (identifier) @name)'
```

Other root fields: `parser` (`tree-sitter` | `antlr4`), `start_rule`, `declaration_types`,
`comment_types`, `self_keywords`, `exports`, `context_types`, `embedded[]`,
`text_normalizers`, `complexity`, `merge`, `exclusive`. ANTLR profiles use `antlr-<dialect>`
grammars and xpath-style captures instead of Tree-sitter patterns.

Layers (`catalog.rs`, `ProfileLayerKind`), lowest to highest:

1. **Runtime** — `<global>/runtime/<version>/ast/queries`, else the compiled stock profiles.
2. **User** — `<global>/ast/queries`.
3. **Project** — `<checkout>/.graphit/ast/queries` (config `ast.queries_dir`).

An upper layer's queries replace base queries with the same `data_key` and append new ones.
A profile can only reference a grammar compiled into the binary.

### Graph model

Node labels and relation types are strings, not an enum. Built in: label `File` and relation
`CONTAINS`. Everything else comes from profiles (≈ 117 labels). Relation types in stock profiles:
`CALLS`, `REFERENCES`, `IMPORTS`, `INHERITS`, `IMPLEMENTS`, `INSTANTIATES`, `DECORATOR`,
`EXPORT`, `READS_FIELD`, `WRITES_FIELD`, and SQL relations `SELECTS`, `INSERTS`, `UPDATES`,
`DELETES`, `ALTERS`, `DROPS`, `WRITES_COLUMN`.

`semantic_graph.rs` produces `AstGraphNode {label, key, properties}` and
`AstGraphEdge {kind, source_key, target_key, uid}`. Language-specific models
(`tree_sitter_model/{ecma,go,python}`, `antlr_engine/model/*`, `semantic/postgresql.rs`) resolve
names and scopes beyond what the generic profile-driven model (`tree_sitter_generic_model/`)
can do.

## Corpus rows

`entity_search.rs`, `corpus.rs`, `native_nn.rs`. Each entity row has:

- identity: `entity_key`, `uid`, `data_key`, `projection_name`
- descriptive: `name`, `kind`, `path`, `path_components`, `language`, `grammar`,
  `namespace`, `name_anchor`, `extent`
- extent: `start_byte`, `end_byte`, `start_line`, `end_line`, `extent_status`
- text: `content` (the entity's source), `projection` (embedding input text)
- provenance: `source_sha256`, `raw_version`, `raw_origin`, `full_source_sha256`
- semantic (nullable): `input_fingerprint`, `vector_id`, `model_generation`,
  `projection_recipe`, `role` (`CodeDocument`), `vector`

FTS indexes cover `name` and `content` with a code tokenizer. "NN" in module names means
nearest-neighbour (vector) search.

## Indexing flow

```mermaid
sequenceDiagram
    participant W as Watcher (graphit-daemon)
    participant S as ProjectSupervisor
    participant P as AST producer (foreground_ast_sources)
    participant D as Lance / Icebug
    participant E as Embedding loop
    W->>S: ChangeBatch {paths, rescan, controls_changed}
    S->>P: index_productive (one producer call at a time)
    loop per FILE
        P->>D: replace path row in source.lance
        P->>P: parse (Tree-sitter / ANTLR) → semantic graph → FilePublication
        P->>D: replace path rows in corpus.lance (text searchable now)
        P->>D: LiveGraph::replace_file → shard + atomic icebug.json swap
    end
    P->>D: batched index maintenance
    P-->>P: SCIP job (Docker) enriches cross-file references
    E->>D: read pending rows, embed, attach vectors if fingerprint still matches
```

- Phases reported by `graphit index status` (`index_control.rs`): `ast.pipeline`,
  `ast.source_graph`, `ast.lexical`, `ast.grammar`, `ast.index_source`, `ast.embeddings`.
  `graphit index run [--module ast|knowledge]` requests a pass.
- A file is searchable and queryable as soon as its own publication commits; the project does
  not wait for a full pass or for embeddings.
- Changes to `.astignore`, `.gitignore`, `project.json` or profile directories trigger a rescan.
  `.astignore` defaults exclude `.git/`, `.graphit/` and the Knowledge docs directory (unless
  `ast.index_docs=true`).
- Producers run at lowered priority and yield to foreground source reads (preemption token).

## Query flow

| Operation | Path |
|---|---|
| `graphit_ast_search` | `fts` (Lance full-text on `name`/`content`), `semantic`/`vector` (`nearest` on `vector`; index for cosine, flat scan for l2/dot), `hybrid` (RRF, k = 60); optional rerank when `search.rerank=true` |
| `graphit_ast_source` | read file text from `source.lance` by path; `entity_source.rs` selects line windows |
| `graphit_ast_query` | Cypher via Ladybug (see [Graph storage](graph-storage.md#cypher-query-path)) |
| `graphit_ast_schema`, `_sample`, `_neighborhood` | direct Parquet/CSR reads |
| `graphit_ast_imports`, `_export` | installed contexts; export as native package |

Installed contexts from the Hub (`imported_graph.rs`, `imported_source.rs`) expose the same
operations over a read-only package (local or S3) without re-indexing.

## Extension points

- **New language on an existing grammar** — add a profile YAML to `.graphit/ast/queries` or
  `<global>/ast/queries`; no rebuild.
- **New stock profile** — add `profiles/queries/<lang>.yaml` and register it in the `STOCK`
  list in `graphit-app/src/ast_profile_loader.rs`.
- **New Tree-sitter grammar** — vendor the generated C sources under `grammars/tree_sitter/<lang>/`
  (with license files), add it to `GRAMMARS` in `tree_sitter_build.rs` and to the builtin table in
  `tree_sitter_engine/builtin.rs`; record provenance in
  [native dependencies](../development/native-dependencies.md#tree-sitter-grammars).
- **New ANTLR dialect** — add the `.g4`, regenerate C++, add it to `build_bridge.rs`, add a
  `NativeDialect` variant and a model.
- **Compiler-aware indexer** — any image that writes `/output/index.scip` can be wired with
  `ast.scip.parsers`; a new maintained family needs a `ScipFamily` variant.
