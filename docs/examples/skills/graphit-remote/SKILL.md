---
name: graphit-remote
description: Read code, documentation and Hub artifacts from a remote Graphit server over MCP.
---

# Graphit Remote

Use this skill when you are connected to a Graphit server without a local checkout of the project,
for example a team server that hosts installed code and documentation contexts.

## Start from the server's tool list

Tools vary by enabled modules and your permissions; use only the `graphit_*` tools announced. For a
module's own instructions, call `graphit_module_skill` (`module`: `ast`, `knowledge`, `memory`,
`task`, `hub`) instead of guessing.

## Find, then read

1. Find the context: `graphit_projects` lists projects, `graphit_hub_search` lists installed
   artifacts (or a provider's catalog with `remote: true`). Note each context's id and version.
2. Search inside it with `project: "<id>@<version>"`: `graphit_knowledge_search` for
   documentation, `graphit_ast_search` for code.
3. Read the original: `graphit_knowledge_get` for a page (`slug` or `path`), `graphit_ast_source`
   for a file, and `graphit_ast_query` (after `graphit_ast_schema`) for relationships.

Search results only locate evidence; quote from what you read.

## Good practice

- Say which context and version an answer came from.
- Continue paginated results with the returned `cursor` until you have what you need.
- If a project, permission or tool is missing, say so instead of working around it.
- Never write credentials or local machine paths into shared records.
