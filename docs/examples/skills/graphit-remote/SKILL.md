---
name: graphit-remote
description: Read code, documentation and Hub artifacts from a remote Graphit server over MCP.
---

# Graphit Remote

Use this skill when you are connected to a Graphit server that has no local checkout of the
project — for example a team server that only hosts installed code and documentation contexts.

## Start from the server's own tool list

Tools vary by server version, enabled modules and your permissions. Read the announced
`graphit_*` tools and use only those. If you need a module's instructions, load them with
`graphit_module_skill` (modules: `ast`, `knowledge`, `memory`, `task`, `hub`) instead of guessing.

## Find, then read

1. Find the context: search the Hub catalog (`graphit_hub_search`) or list installed artifacts
   (`graphit_hub_list`, `graphit_ast_imports`). Note each artifact's id and exact version.
2. Search inside it: `graphit_knowledge_search` for documentation, `graphit_ast_search` for code,
   selecting the installed artifact by id and version.
3. Read the original: `graphit_wiki_source` for a page slug, `graphit_ast_source` for a file, and
   `graphit_ast_query` (after `graphit_ast_schema`) for relationships.

Search results only locate evidence; quote from the source you read.

## Good practice

- Report which artifact and version an answer came from.
- Ask for `"ai_optimized": false` when you need JSON instead of the compact text format.
- Continue paginated results with the returned cursor until you have what you need.
- If a project, permission or tool is missing, say so instead of working around it.
- Never write credentials or local machine paths into shared records.
