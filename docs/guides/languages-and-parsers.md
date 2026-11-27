---
title: "Languages and parsers"
description: "Supported languages, grammar selection, compiler indexers in Docker and custom language profiles."
---

# Languages and parsers

## Supported languages

| Area | Languages and formats |
|---|---|
| Application and systems | C, C++, C#, Clojure, Dart, Elixir, Go, Groovy, Haskell, Java, Julia, Kotlin, Lua, Objective-C, PHP, Python, R, Ruby, Rust, Scala, Swift, Zig |
| Web | JavaScript (with JSX), TypeScript, TSX, HTML, CSS, Svelte, Vue |
| Data, interfaces, configuration | SQL, GraphQL, Protocol Buffers, JSON, XML, YAML, TOML, HCL, Dockerfile, Bash |
| Legacy | COBOL 85 |
| SQL dialects (opt-in) | Oracle PL/SQL, PostgreSQL (with PL/pgSQL bodies), DB2, T-SQL |

The depth of extraction differs by language. HTML, Vue and Svelte also index embedded scripts and
styles. Markdown is handled by [Knowledge](knowledge.md), not by the code graph.

## How files are indexed

1. **Compiler indexers (SCIP).** For languages with a maintained Graphit indexer image, the
   daemon runs it in Docker and imports its precise cross-file symbols. Images come from
   `ghcr.io/graphit-labs/graphit-scip-<family>`.
2. **Built-in parsers.** Otherwise, and whenever Docker or the image is unavailable, Graphit uses
   its built-in Tree-sitter and ANTLR parsers.

Docker is optional. `GRAPHIT_AST_SCIP_PULL_POLICY` controls image pulls: `always` (default),
`missing` or `never`.

## Choose grammars

```bash
# Use the PostgreSQL dialect for .sql and PL/SQL for .pks
graphit config set ast.grammar '.sql=antlr-postgresql,.pks=antlr-plsql'

# Only index these languages
graphit config set ast.grammars_whitelist 'rust,typescript'

# Never use this grammar
graphit config set ast.grammars_blacklist 'tree-sitter-sql'
```

Names can be the language (`python`), the full grammar name (`tree-sitter-python`,
`antlr-plsql`) or its suffix (`plsql`). The blacklist wins over the whitelist. The ANTLR grammars
are `antlr-plsql`, `antlr-postgresql`, `antlr-tsql`, `antlr-db2` and `antlr-cobol85`.

## Add a compiler indexer for an extension

Map file extensions to any Docker image that writes a SCIP index:

```bash
graphit config set ast.scip.parsers '.zig=registry.example.com/team/scip-zig:1'
graphit config set ast.scip.parsers ''     # clear
```

The image runs with these mounts and variables:

| Path / variable | Meaning |
|---|---|
| `/source` | the project, read-only |
| `/workspace` | a writable overlay of the project; run the indexer here |
| `/cache`, `/cache/target` | persistent caches (per image; per project and version) |
| `/output/index.scip` | where the image must write the SCIP protobuf index |
| `GRAPHIT_SCIP_TIMEOUT_MS` | time budget for the run |
| `GRAPHIT_SCIP_UID`, `GRAPHIT_SCIP_GID` | host user to run as after mounting |

The easiest base is the `scip-entrypoint` binary from the graphit-scip project, which sets up the
overlay and user and then runs `/usr/local/bin/graphit-scip-run`:

```dockerfile
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends mount util-linux \
    && rm -rf /var/lib/apt/lists/*
COPY --chmod=0755 scip-entrypoint /usr/local/bin/scip-entrypoint
COPY --chmod=0755 my-scip-indexer /usr/local/bin/graphit-scip-run
ENTRYPOINT ["/usr/local/bin/scip-entrypoint"]
```

Paths in the index must be relative to the project root with forward slashes. Exit non-zero on
failure. Use an image digest when you need a fixed version; private registries use your normal
`docker login`.

## Customize extraction with profiles

Each built-in language has a YAML profile that says which syntax nodes become entities and
relationships. Override or extend one by placing a YAML file in:

1. `<project>/.graphit/ast/queries/` (project, wins), or
2. `~/.graphit/ast/queries/` (your machine).

With `merge: true`, the file is applied on top of the built-in profile, so you only write what
changes:

```yaml
language: go
merge: true
queries:
  - data_key: build_tags
    graph_label: Constant
    pattern: '((comment) @name (#match? @name "go:build"))'
```

Profiles can add entity labels and relationship types, choose which labels get semantic vectors,
define export rules and complexity, and parse languages embedded in other files. Profiles work
with the grammars built into Graphit; adding a brand-new grammar requires a Graphit build (or a
compiler image, above). All fields are in the [AST profile reference](../reference/ast-profiles.md).

To check a profile, index a small sample and inspect the result with `graphit ast query` and
`graphit ast source`. Invalid profile files are reported and skipped.

## Troubleshooting

| Symptom | Check |
|---|---|
| Files are not indexed | extension spelling, ignore files, whitelist/blacklist, `ast.grammar` for exclusive grammars |
| `unknown … grammar` | the grammar name exists, and the profile loaded |
| Custom image does not run | `graphit config get ast.scip.parsers`, image name, `docker login`, daemon logs |
| A profile edit has no effect | file ends in `.yaml`/`.yml`, `language` matches, no unknown fields |
| Merged profile lost behavior | lists replace as a whole under `merge: true`; replace the full profile to clear values |
