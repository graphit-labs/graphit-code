---
title: "Code investigation (AST)"
description: "Search code, query the code graph with Cypher, follow relationships and read source."
---

# Code investigation (AST)

The AST module indexes your code into a graph of entities (files, classes, functions, methods,
tables, …) and relationships (`CALLS`, `CONTAINS`, `INHERITS`, `IMPLEMENTS`, `REFERENCES`, …).
Agents use it through MCP; the same operations work from the CLI and the web UI.

The usual flow is **search → query → read**: find a candidate, confirm how it connects with a
graph query, then read only the lines you need.

## Search

```bash
graphit ast search "payment retry" --mode fts
graphit ast search "where do we validate tokens" --mode hybrid --limit 10
```

Modes: `fts` (lexical, no model), `semantic`, `hybrid` (default) and `vector`; all but `fts` need
an [embedding model](ai-models.md). Results give each entity's key, label, name, file and line.

## Query the graph

Look at the schema first, then write read-only Cypher:

```bash
graphit ast schema              # labels and relationships
graphit ast schema --sample     # plus example rows

# who calls Checkout
graphit ast query "MATCH (a:Function)-[:CALLS]->(b:Function) WHERE b.name = 'Checkout' RETURN DISTINCT a.name"

# what Checkout calls, with a parameter
graphit ast query "MATCH (a:Function)-[:CALLS]->(b) WHERE a.name = \$name RETURN DISTINCT b.name" \
  --param-string name=Checkout
```

Labels and properties differ by language. A query the engine cannot run returns an error, which
is not the same as "no callers".

Callers, callees and impact of one entity come straight from the graph's relationships, nearest
first, without Cypher. The first read of a graph version indexes its `CALLS` and `REFERENCES`
edges in memory; later reads answer in milliseconds, for local, remote and Hub graphs alike.
After an incremental index update, the next read rereads only the shards the update rewrote:

```bash
graphit ast reach <key-from-search> --label Function                       # direct callers
graphit ast reach <key-from-search> --label Function --direction outgoing  # what it calls
graphit ast reach <key-from-search> --label Function --depth 3             # impact, three hops
```

Pass the label from the search result: without it every label is searched for the key.

Page through every neighbour of one entity over any relationship:

```bash
graphit ast neighborhood <key-from-search> --label Function --direction incoming
```

## Read source

```bash
graphit ast source --path src/payments/retry.rs --start 40 --end 90
graphit ast source --path src/payments/retry.rs --pattern "fn backoff"
graphit ast source --entity Checkout
```

Any file in the project can be read, including languages Graphit does not parse.

## Other projects and installed contexts

Every command takes `--project`: a project ID, name, directory, or an installed context
`id@version`. Indexed code installed from the [Hub](hub.md) (listed in the web UI under **Hub →
Installed**) can be queried without cloning it:

```bash
graphit ast search "invoice" --project payments-code@2026.11.1
graphit ast export --output code.pkg                # package this project's graph
```

## In the web UI

`graphit ui` → **Code**:

- One search box finds symbols by name or by what they do; *Advanced* picks the search mode,
  similarity metric and rerank.
- Opening a symbol shows its source with the symbol's lines highlighted, next to **Callers**,
  **Calls** and **Impact** (everything that reaches it within one to three hops of calls and
  references). Each symbol has its own link (`/code/symbol/<key>`) to share.
- **Advanced query** runs read-only Cypher against the project's graph, with examples to start from.

![Code view with the source of Checkout, its callers, the code it calls and its impact](../site/assets/code-investigation.jpg)

## Indexing

The daemon indexes the project after `graphit init` and re-indexes changed files as you work:

```bash
graphit index status
graphit index run --module ast --wait-ms 60000
```

Where a compiler-grade indexer exists (SCIP, run in Docker), Graphit uses it for precise
cross-file references; otherwise it uses its built-in Tree-sitter and ANTLR parsers. Docker is
optional. Each Git branch or worktree has its own project version; versions share unchanged data.
Supported languages, grammar choice and custom indexers: [Languages and parsers](languages-and-parsers.md).
