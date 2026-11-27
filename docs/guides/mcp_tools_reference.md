---
title: "MCP tools"
description: "The Graphit MCP tool families and how to see the exact tool list."
---

# MCP tools

Agents use Graphit through MCP tools named `graphit_*`. The exact list depends on your version,
enabled modules and permissions, so get it from the server rather than from documentation:

- ask the agent to list its Graphit tools, or call `tools/list` from any MCP client on
  `graphit mcp` (stdio) or `http://<host>:<port>/mcp`;
- the CLI offers the same operations: `graphit <module> --help`.

## Tool families

| Family | Purpose |
|---|---|
| `graphit_ast_*` | search code, run Cypher queries, read source, inspect schema and neighbors, list and export installed code contexts |
| `graphit_knowledge_*`, `graphit_wiki_*` | search, list, lint and read wiki pages, page history, export |
| `graphit_memory_*` | search and index Memory |
| `graphit_task_*` | read, search, create and update sessions and tasks; comments, progress, completion |
| `graphit_hub_*` | search remote catalogs, install, update, sync and remove artifacts, publish |
| `graphit_projects_*` | list and look up local projects |
| `graphit_index_*` | indexing status and rescans |
| `graphit_module_skill` | load the usage instructions of a module on demand |
| `graphit_sync` | reconcile installed artifacts and agent files |

Structured results are returned in a compact text format by default; pass `"ai_optimized": false`
for JSON.

The generated input schemas of the current release are in
[mcp-input-schemas.json](../reference/mcp-input-schemas.json).
