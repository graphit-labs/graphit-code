---
title: "MCP tools"
description: "The Graphit tools agents call over MCP: what each does, its key arguments and example calls."
---

# MCP tools

Agents use Graphit through 23 MCP tools served by `graphit mcp` (stdio) or
`http://<host>:<port>/mcp`. A tool is listed only when its module is enabled and the caller may use
it. The full input schemas are generated into
[mcp-input-schemas.json](../reference/mcp-input-schemas.json).

## Conventions

- **`project?`** selects what a tool reads or writes: a project ID, name, absolute directory, or an
  installed context `id@version`. Omitted: the current project. Memory tools also take
  **`scope?`**: `project` (default) or `user`.
- **`published?`** `{provider, producer}` on the AST and Knowledge read tools, with
  `project: "id@version"`: read a release published on that Broker provider by that project without
  installing it, with your own Hub read access.
- Lists take `limit?` (default 20) and return `{items, cursor?}`; pass `cursor` back for the next
  page.
- Results are compact TOON text. Errors are `{error: {code, message}}`.
- Writes return `{id, status}` (task save), `{id}` (task note) or `{id, revision}` (memory save).
  Fields you leave out are kept. The last write wins; there are no locks, tokens or required
  reasons.

## Code (AST)

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_ast_search` | rank code entities by text or meaning | `query`, `mode?` (`fts`, `semantic` default, `hybrid`, `vector`), `limit?` |
| `graphit_ast_query` | run read-only Cypher on the code graph | `cypher`, `params?` |
| `graphit_ast_schema` | labels and relationships of the graph | `sample?` (add example rows) |
| `graphit_ast_source` | read source by file or entity | `path?` or `entity?`, `lines? {start,end}`, `pattern?` |
| `graphit_ast_neighborhood` | page through one entity's neighbours | `key`, `label`, `relationship?`, `direction?` (`outgoing`, `incoming`) |

## Knowledge

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_knowledge_search` | search wiki pages | `query`, `mode?` (`fts` default, `semantic`, `hybrid`) |
| `graphit_knowledge_get` | read one page | `slug` or `path` (source path), `lines?` |
| `graphit_knowledge_list` | list pages, lint findings or the change log | `view?` (`heads` default, `lint`, `log`) |
| `graphit_knowledge_ask` | answer a question from the pages; returns `{answer, sources}` | `question`, `model`, `slugs?` (default: top 5 lexical matches) |

`graphit_knowledge_ask` is listed only when an agent CLI for Ask is available (`ai.cli` or the
selected agent).

## Memory

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_memory_search` | search memories; without `text`, list with filters | `text?`, `mode?`, `classification?`, `tag?`, `mandatory?`, `important?`, `deleted?` |
| `graphit_memory_get` | read one memory | `id`, `history?` |
| `graphit_memory_save` | create (no `id`) or change a memory | `id?`, `title?`, `body?`, `classification?`, `tags?`, `mandatory?`, `important?`, `references?` |
| `graphit_memory_delete` | delete a memory (history is kept) | `id` |

```json
{"title": "Release from main only", "body": "Tags are cut from main after CI is green.",
 "classification": "decision", "tags": ["release"], "mandatory": true}
{"id": "01JD…", "important": true}
{"id": "01JD…", "scope": "user"}
```

The first is a `graphit_memory_save` create, the second a change of one field; the third deletes a
personal memory with `graphit_memory_delete`.

## Tasks

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_task_find` | list or search tasks (default) or sessions | `kind?`, `text?`, `mode?`, `status?`, `session_id?`, `blocked?`, `flagged?` |
| `graphit_task_get` | read a task or session (a session includes its tasks) | `id`, `history?` (last 50 events), `comments?` |
| `graphit_task_save` | create (`kind`, no `id`) or change a task or session | `id?`, `kind?`, `title?`, `description?`, `strategy?`, `session_id?`, `parent_id?`, `depends_on?`, `priority?`, `schedule?`, `acceptance?`, `status?`, `flagged?`, `commit?`, `references?` |
| `graphit_task_note` | record progress (replaces it) or add a comment | `id`, `body`, `kind?` (`progress` default, `note`, `decision`, `problem`, `lesson`, `knowledge`), `next_step?` |

```json
{"kind": "session", "title": "Speed up indexing", "description": "Cut cold index time in half."}
{"kind": "task", "session_id": "01JE…", "title": "Profile the parser", "acceptance": ["flamegraph attached"]}
{"id": "01JF…", "status": "in_progress"}
{"id": "01JF…", "body": "Parser is 70% of wall time", "next_step": "try incremental parse"}
{"id": "01JF…", "body": "Keep tree-sitter; switch to incremental", "kind": "decision"}
```

The first three are `graphit_task_save` calls (create a session, create a task, start it); the last
two are `graphit_task_note` calls. Status values: `open`, `in_progress`, `completed`, `cancelled`.

## Hub

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_hub_search` | list installed artifacts (`query` = ID prefix); with `remote`, list a provider's producers (`query` = name prefix) or one `producer`'s catalog | `type?`, `id?`, `remote?`, `provider?`, `producer?`, `query?` |
| `graphit_hub_read` | read an installed artifact's manifest or one file | `type`, `id`, `version?`, `path?` |
| `graphit_hub_install` | install, update or remove an artifact in the project | `action` (`install`, `update`, `remove`), `type`, `id`, `version?`, `provider?`, `producer?` |

```json
{"action": "install", "provider": "company", "producer": "01JA…", "type": "skill", "id": "review-checklist"}
```

Publishing, local and native installs, sync and forget are CLI-only (`graphit hub …`).

## Shared

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_projects` | list known projects with versions, checkouts and index state; `current` marks the session's project (the checkout `graphit mcp` started in, or `project`), else the daemon's selection | `query?`, `project?` |
| `graphit_references` | links from or to a task, session or Knowledge page | `id`, `kind` (`task`, `session`, `knowledge`), `direction?` |
| `graphit_module_skill` | load a module's usage instructions on demand | `module` (`task`, `memory`, `ast`, `hub`, `knowledge`), `reference?` |

## Helper agents and Live

The helper agents run on a filtered set of the same tools:

| Role | Tools |
|---|---|
| Scout (16, read-only) | AST (5), Knowledge search/get/list, Memory search/get, Task find/get, Hub search/read, references, module skill |
| Tracker (13, read-only) | AST (5), Knowledge search/get/list, Task find/get, references, module skill, `graphit_git` |
| Scribe (9) | Memory search/get/save/delete, Task find/get/note, references, module skill |

`graphit_git` returns Git status, or the `worktree` or `staged` diff when `diff` is given; only
the Tracker role has it. **Live search** gives its agent the read-only tools: on a local daemon
every read-only Root tool (AST, Knowledge, Memory, Task and sessions, references, projects, Hub
reads) for the chosen projects; with a Broker account, AST search/query/schema/source, Knowledge
search/get/list and `graphit_projects`, scoped to the selected Hub contexts, installed or
published.

The same operations are available from the [CLI](../reference/cli.md).
