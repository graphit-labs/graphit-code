---
title: "Code investigation"
description: "Search code, query the AST graph with Cypher, follow relationships and read source from the CLI, agents and the web UI."
---

# Code investigation

The AST module indexes your code into a graph of entities (files, classes, functions, methods,
tables, …) and relationships (`CALLS`, `CONTAINS`, `INHERITS`, `IMPLEMENTS`, `REFERENCES`, …). Agents
use it through MCP; you can use the same operations from the CLI and the web UI.

The typical flow is **search → query → read**: find a candidate by name or meaning, confirm how it
connects with a graph query, then read just the relevant source.

## Search

```bash
graphit ast search "payment retry" --mode fts
graphit ast search "where do we validate tokens" --mode hybrid --top-k 10
```

Modes: `fts` (lexical, no model), `semantic` and `hybrid` (need an [embedding model](ai-models.md)).
`ast search` defaults to `semantic`. Results include each entity's type, name, file and line.

## Query the graph

Inspect the schema first, then write read-only Cypher:

```bash
graphit ast schema
graphit ast sample
```

Who calls a function:

```bash
graphit ast query "MATCH (a:Function)-[:CALLS]->(b:Function) WHERE b.name = 'Checkout' RETURN DISTINCT a.name"
```

What a function calls, using a parameter:

```bash
graphit ast query "MATCH (a:Function)-[:CALLS]->(b) WHERE a.name = \$name RETURN DISTINCT b.name" \
  --param-string name=Checkout
```

Labels and properties differ by language; `ast schema` shows what your index contains. Anchor a
query on a specific entity and return the reached nodes with `DISTINCT`. A query the engine cannot
run returns an error — that is not the same as "no callers".

Page through all relationships of one node:

```bash
graphit ast neighborhood --anchor-label Function --anchor-key <key-from-search> --direction incoming
```

## Read source

```bash
graphit ast source src/payments/retry.rs --start 40 --end 90 --line-numbers
graphit ast source src/payments/retry.rs --pattern "fn backoff" --after 15
graphit ast source Cargo.toml --head 20
```

Options: `--head`, `--tail`, `--start/--end`, `--pattern` (with `--regex`, `--before`, `--after`),
`--entity` to read one indexed entity. Any file in the project can be read, even in languages
Graphit does not parse.

## In the web UI

Open `graphit ui` and go to **Code intelligence**:

- **Relationship map** groups the loaded result by directory, file, language or configured cluster
  and shows incoming and outgoing relationships for a boundary or an entity. Click a neighbor to
  keep exploring; **Back** returns.
- **Inspect source & impact** opens the entity's source and the code that may be affected by
  changing it (incoming calls up to two hops).
- **Find & inspect** runs ranked search; **Query lab** runs Cypher (and can draft a query with AI
  for you to edit and run).

![Relationship map around Checkout](../site/assets/code-investigation.jpg)

Counts in the map describe the loaded result, not the whole repository.

## Indexing

The daemon indexes the project after `graphit init` and re-indexes changed files as you work.
Each file is searchable as soon as it is processed. Check progress or force a rescan:

```bash
graphit index status
graphit index run
```

Where available, Graphit uses compiler-grade indexers (SCIP, run in Docker) for more precise
cross-file relationships, and falls back to its built-in Tree-sitter/ANTLR parsers otherwise.
Docker is optional. See [Languages and parsers](languages-and-parsers.md).

Each Git branch or worktree has its own project version; versions share unchanged data instead of
copying it.

## Other projects and installed contexts

`--project-dir <path>` targets another local project. Indexed code published to the
[Hub](hub.md) can be installed and queried without cloning the repository:

```bash
graphit ast imports
graphit ast search "invoice" --context <id>@<version>
```

`graphit ast export --output code.pkg` packages the current project's graph.
