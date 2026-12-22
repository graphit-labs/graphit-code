---
title: "MCP tools"
description: "The Graphit tools agents call over MCP: what each does, its key arguments and example calls."
---

# MCP tools

Agents use Graphit through 29 MCP tools served by `graphit mcp` (stdio) or
`http://<host>:<port>/mcp`. A tool is listed only when its module is enabled and the caller may use
it. The full input schemas are generated into
[mcp-input-schemas.json](../reference/mcp-input-schemas.json).

## Conventions

- **`project?`** selects what a tool reads or writes: a project ID, name, absolute directory, or an
  installed context `id@version`. Omitted: the current project. Memory tools also take
  **`scope?`**: `project` (default) or `user`; Answer tools take it too, with `user` as the
  default.
- **`published?`** `{provider, producer}` on the AST and Knowledge read tools, with
  `project: "id@version"`: read a release published on that Broker provider by that project without
  installing it, with your own Hub read access.
- Lists take `limit?` (default 20) and return `{items, cursor?}`; pass `cursor` back for the next
  page.
- Results are compact TOON text. Errors are `{error: {code, message}}`.
- Writes return `{id, status}` (task save), `{id}` (task note), `{id, revision}` (memory save)
  or `{id, scope, revision, title}` (Answer save and share). Fields you leave out are kept. The
  last write wins, except for Answers: a change may pass the `revision` it read and is refused
  (`answer_changed`) when that is no longer current.

## Search

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_search` | one ranked search over tasks, sessions, memories, Answers, Knowledge and code; start recall here | `text`, `mode?` (`hybrid` default, `fts`, `semantic`), `kinds?` (`task`, `session`, `memory`, `answer`, `knowledge`, `ast`), `scope?` (`project`, `user`, `all` default), `since?`, `until?`, `sort?` (`relevance` default, `recent`, `timeline`), `period?` (`day`, `week`, `month`), `limit?` (20, at most 100) |

The modules' rankings are merged with reciprocal rank fusion. `since`/`until` take an RFC 3339
time, a date or a span back from now (`7d`, `2w`) and leave out undated code hits. The result is
`{mode, sort, total, hits, legs, timeline?}`: each hit has `kind`, `id`, `scope`, `title`,
`snippet?`, `score`, `created_at`, `updated_at` and, for project hits, `version`; each leg reports
`ok`, `degraded` (searched by words only, with `reason`), `skipped` (`disabled`, `permission` or
`unavailable`) or `failed` (`code`). See [Search](search.md).

```json
{"text": "webhook retries", "kinds": ["memory", "answer", "session"], "since": "30d", "sort": "timeline"}
```

## Code (AST)

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_ast_search` | rank code entities by text or meaning | `query`, `mode?` (`fts`, `semantic`, `hybrid` default, `vector`), `limit?` |
| `graphit_ast_query` | run read-only Cypher on the code graph | `cypher`, `params?` |
| `graphit_ast_schema` | labels and relationships of the graph | `sample?` (add example rows) |
| `graphit_ast_source` | read source by file or entity | `path?` or `entity?`, `lines? {start,end}`, `pattern?` |
| `graphit_ast_neighborhood` | page through one entity's neighbours | `key`, `label`, `relationship?`, `direction?` (`outgoing`, `incoming`) |
| `graphit_ast_reach` | callers (`incoming`), callees (`outgoing`) or impact (`depth` > 1) of one entity, nearest first, each node once with its distance; answered from an in-memory index of the relationships, in milliseconds | `key`, `label?` (narrows the lookup), `direction?` (`incoming` default), `depth?` (1–8, default 1), `relationships?` (default `CALLS`, `REFERENCES`), `limit?` (default 50) |

## Service mesh

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_mesh` | the [service mesh](mesh.md) agents keep in each system's `.graphit/mesh.yaml`: systems, resources (databases, caches, search, object stores, brokers), outside systems, interfaces, dependencies and the edges between them across projects and versions (locally the installed projects; the Broker's complete mesh for Broker users); the registry of system names; what a contract change breaks and what an outage takes down; the [history](mesh.md#history) of every system and the mesh at any past moment (the latest when none is given); Scout and Tracker read the mesh of their project | `operation` (`lookup`, `file`, `graph`, `system`, `consumers`, `providers`, `impact`, `outage`, `drift`, `history`, `compare`, `search`), `query?` (lookup: a name, alias, host or id; search: words an entry of any revision must hold), `node?` (lookup: `project`, `resource`, `external`), `system?` (project id, name or alias, default this one; for `outage` also a `resource:` or `external:` node id), `version?`, `kind?` (`http`, `grpc`, `graphql`, `topic`, `package`, `database`, `resource`), `identity?`, `depth?` (impact 1–8, default 3; outage 1–12, default 6), `versions?` (graph: `default`, `all`), `at?` (the mesh as it was then: an RFC 3339 time or a date), `revision?` (one system's revision; compare: the one to compare from), `to_revision?` (compare, default the latest), `before?` (history: revisions older than this one), `limit?` (history 1–100, default 20; search 1–200, default 50) |
| `graphit_mesh_save` | record in `.graphit/mesh.yaml` an interface, a dependency on a registered system, a resource it uses or owns, an outside system, an alias or the description; refused with candidates when a name is unknown, ambiguous or looks like a registered system | `side` (`provides`, `consumes`, `external`, `alias`, `description`), `identity`, `kind?`, `role?`, `version?`, `target?` (project id, name or alias, or `external:<id>`), `target_name?` (a project not installed here), `target_version?`, `name?` and `aliases?` (an outside system), `evidence? [{path,line?,end_line?}]` (required for interfaces and dependencies), `note?`, `confirm_distinct?` (ids checked to be different systems) |
| `graphit_mesh_delete` | remove an entry from `.graphit/mesh.yaml` (an outside system only when nothing uses it) | `side`, `identity?` (omitted for the description), `kind?`, `target?` |

```json
{"operation": "impact", "kind": "http", "identity": "GET /orders/{}", "depth": 2}
{"side": "consumes", "kind": "topic", "identity": "kafka:orders.created", "target": "orders",
 "evidence": [{"path": "src/listener.ts", "line": 12}]}
```

## Knowledge

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_knowledge_search` | search wiki pages | `query`, `mode?` (`fts` default, `semantic`, `hybrid`) |
| `graphit_knowledge_get` | read one page | `slug` or `path` (source path), `lines?` |
| `graphit_knowledge_list` | list pages, lint findings or the change log | `view?` (`heads` default, `lint`, `log`) |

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

## Answers

An Answer is a saved explanation: a question and its Markdown document, with every revision
kept. Completed Live search turns become the asker's Answers; agents and the CLI save more. See
[Answers](answers.md).

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_answer_search` | search Answers; without `text`, list the latest | `text?`, `mode?` (`hybrid` default, `fts`, `semantic`), `limit?`, `cursor?`, `scope?` |
| `graphit_answer_get` | read one Answer | `id`, `thread?` (question and refinements), `history?` (every revision), `scope?` |
| `graphit_answer_save` | create (`question`, `document`, no `id`) or change one: a whole `document`, a `replacement` of a quoted passage, or `references` | `id?`, `question?`, `document?`, `title?`, `replacement? {quote {text, start?, end?}, text}`, `revision?`, `note?`, `references?`, `scope?` |
| `graphit_answer_delete` | delete an Answer (history is kept) | `id`, `revision?`, `scope?` |
| `graphit_answer_share` | list your Answers' share state, share one into the project, or take a shared one back | `operation` (`list`, `share`, `unshare`), `id?`, `revision?`, `state?` (`all`, `private`, `shared`), `limit?`, `cursor?` |

```json
{"question": "How are refunds retried?", "document": "The queue redelivers three times …"}
{"id": "01JG…", "revision": 2, "replacement": {"quote": {"text": "three times"}, "text": "five times"}, "note": "retry count changed"}
{"operation": "share", "id": "01JG…"}
```

The first two are `graphit_answer_save` calls (keep an explanation, fix one passage); the third
shares it with `graphit_answer_share`. A quote without `start`/`end` must occur exactly once
(`quote_ambiguous` otherwise). Sharing moves the Answer from your own into the project; only its
sharer may unshare it, which moves it back. Without an embedding model, search falls back to
`fts` and says `degraded: "model_unavailable"`.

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

Installing an `mcp` server artifact runs `uv sync` first; a failure leaves nothing written and the
error's `message` says why, with the code `uv_missing` when uv is not on `PATH` (see
[MCP server artifacts](hub.md#mcp-server-artifacts)).

## Shared

| Tool | Does | Key arguments |
|---|---|---|
| `graphit_projects` | list known projects with versions, checkouts and index state; `current` marks the session's project (the checkout `graphit mcp` started in, or `project`), else the daemon's selection | `query?`, `project?` |
| `graphit_references` | links from or to a task, session or Knowledge page | `id`, `kind` (`task`, `session`, `knowledge`), `direction?` |
| `graphit_module_skill` | load a module's usage instructions on demand | `module` (`task`, `memory`, `ast`, `hub`, `knowledge`), `reference?` |

## Helper agents and Live

The helper agents run on a filtered set of the same tools; their `graphit_search` covers the run's project only, and skips what the role may not read:

| Role | Tools |
|---|---|
| Scout (19, read-only) | search, AST (5), Knowledge search/get/list, Memory search/get, Answer search/get, Task find/get, Hub search/read, references, module skill |
| Tracker (16, read-only) | search, AST (5), Knowledge search/get/list, Answer search/get, Task find/get, references, module skill, `graphit_git` |
| Scribe (14) | search, Memory search/get/save/delete, Answer search/get/save/delete, Task find/get/note, references, module skill |

`graphit_git` returns Git status, or the `worktree` or `staged` diff when `diff` is given; only
the Tracker role has it. Roles keep project Answers only and cannot share. **Live search** gives
its agent the read-only tools: on a local daemon every read-only Root tool (AST, Knowledge,
Memory, Answers, Task and sessions, references, projects, Hub reads) for the chosen projects; with
a Broker account, `graphit_search`, AST search/query/schema/source, `graphit_mesh` (the Broker's
mesh as the asker may read it with `mesh:read`, now or at a past moment), Knowledge
search/get/list, Answer search/get (the asker's own) and `graphit_projects`, scoped to the
selected Hub contexts, installed or published.

The same operations are available from the [CLI](../reference/cli.md).
