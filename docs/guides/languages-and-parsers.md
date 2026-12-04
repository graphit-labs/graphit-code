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

Extraction depth differs by language. HTML, Vue and Svelte also index embedded scripts and styles.
Markdown is handled by [Knowledge](knowledge.md), not the code graph.

## How files are indexed

1. **Compiler indexers (SCIP).** Where a maintained Graphit indexer image exists
   (`ghcr.io/graphit-labs/graphit-scip-<family>`), the daemon runs it in Docker and imports its
   precise cross-file symbols. Graphit passes the project and gets back a `.scip` index: the
   project is mounted read-only, everything the indexer writes lands in an overlay discarded after
   the run, and caches under `cache/scip/` are kept so reindexing is faster. Download caches are
   shared by every project of a family; build state such as a Python venv, a CMake build or a Rust
   target directory is kept per project and version, so it never leaks between projects. C and C++
   also receive the project's host path (`GRAPHIT_SCIP_HOST_ROOT`), so host paths in
   `compile_commands.json` resolve inside the container.
   With `ast.scip.<family>.command` set (global, environment or command line), the daemon runs
   that local executable for the family instead of its image: the image's own entrypoint, in an
   environment that already holds the family's toolchain, such as a container derived from the
   image. It gets a copy of the project, so it needs no overlay, no privileges and no Docker
   ([SCIP without Docker](indexing-workers.md#scip-without-docker)).
2. **Built-in parsers.** Otherwise, or when Docker, the image or the local command is
   unavailable or fails, Graphit uses its Tree-sitter and ANTLR parsers.

`GRAPHIT_AST_SCIP_PULL_POLICY` controls image pulls: `always` (default), `missing` or `never`.

## Choose grammars

```bash
graphit config set ast.grammar '.sql=antlr-postgresql,.pks=antlr-plsql'   # per extension
graphit config set ast.grammars_whitelist 'rust,typescript'               # only these
graphit config set ast.grammars_blacklist 'tree-sitter-sql'               # never this
```

Names can be the language (`python`), the full grammar name (`tree-sitter-python`, `antlr-plsql`)
or its suffix (`plsql`). The blacklist wins. ANTLR grammars: `antlr-plsql`, `antlr-postgresql`,
`antlr-tsql`, `antlr-db2`, `antlr-cobol85`.

## Add a compiler indexer

Map extensions to any Docker image that writes a SCIP index:

```bash
graphit config set ast.scip.parsers '.zig=registry.example.com/team/scip-zig:1'
graphit config set ast.scip.parsers ''     # clear
```

| Path / variable | Meaning |
|---|---|
| `/source` | the project, read-only |
| `/workspace` | a writable overlay of the project; run the indexer here |
| `/cache`, `/cache/project` | persistent caches: `/cache` per image for downloads, `/cache/project` per project version for build state |
| `/output/index.scip` | where the image writes the SCIP index |
| `GRAPHIT_SCIP_TIMEOUT_MS` | time budget |
| `GRAPHIT_SCIP_UID`, `GRAPHIT_SCIP_GID` | host user to run as |

The easiest base is the `scip-entrypoint` binary from the graphit-scip project, which prepares the
overlay and user and then runs `/usr/local/bin/graphit-scip-run`:

```dockerfile
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends mount util-linux \
    && rm -rf /var/lib/apt/lists/*
COPY --chmod=0755 scip-entrypoint /usr/local/bin/scip-entrypoint
COPY --chmod=0755 my-scip-indexer /usr/local/bin/graphit-scip-run
ENTRYPOINT ["/usr/local/bin/scip-entrypoint"]
```

Index paths must be relative to the project root with forward slashes; exit non-zero on failure.

## Customize extraction with profiles

Each built-in language has a YAML profile saying which syntax nodes become entities and
relationships. Override or extend one with a YAML file in `<project>/.graphit/ast/queries/` (wins)
or `~/.graphit/ast/queries/`. With `merge: true` you only write what changes:

```yaml
language: go
merge: true
queries:
  - data_key: build_tags
    graph_label: Constant
    pattern: '((comment) @name (#match? @name "go:build"))'
```

Profiles can add labels and relationship types, choose which labels get vectors, and parse embedded
languages. They work with the grammars built into Graphit; a brand-new grammar needs a Graphit
build or a compiler image. All fields: [AST profile reference](../reference/ast-profiles.md). Check
a profile by indexing a small sample and inspecting it with `graphit ast query`. Invalid profiles
are reported and skipped; under `merge: true` lists replace as a whole.
