# Servers and CLI

`crates/graphit-app` composes everything into the `graphit` binary: the CLI, the daemon's HTTP
listener, the MCP servers, agent integration and the embedded web UI.

## CLI

`src/main.rs` → `src/cli.rs` (clap derive). Record and code commands are declared in
`cli_catalog.rs`: each one serializes its flags into the arguments of one catalogue tool
(`task find` → `task_find`) and calls the daemon, so the CLI and agents share one implementation.

- **In-process** commands need no daemon: `config`, auth (`provider`, `account`, `login`, …),
  `init`, `remove`, `uninstall`, `self-update`, `models`, `ui`, `tray`, daemon control.
- **Daemon clients** resolve the project, start the daemon if needed (`ensure_source()`), then
  call `/mcp` (catalogue tools), `/admin/mcp` (CLI-only tools) or an admin route.

The command list is in the [CLI reference](../reference/cli.md).

## HTTP listener

One listener per daemon (`source_server.rs::serve_composed`), on loopback by default.

| Route | Serves | Caller |
|---|---|---|
| `/mcp` | the agent tool catalogue (Root MCP) | `graphit mcp`, the CLI, HTTP MCP clients |
| `/admin/mcp` | CLI-only tools: index, hub publish/install-local/install-native/sync/forget, exports, labels, session hook | the CLI |
| `/roles/mcp` | the Role catalogue, filtered per grant | helper agent runs |
| `/admin/{daemon,auth,projects,roles,hooks,coordinator,packages/install}` | daemon control and installation | the CLI |
| `/api/tasks/native/{op}`, `/api/records/native/{op}`, `/api/git/records` | Task, Memory and Git record operations | CLI, hooks, UI |
| `/api/{tasks,memory,user-memory,knowledge,ast,hub,live,projects,…}` | browser APIs | the web UI |
| `/auth/*` | Broker sign-in for the browser | the web UI |
| `/.well-known/oauth-protected-resource[/mcp]` | MCP protected resource metadata, when a Broker provider names the MCP resource | web MCP clients |

Programmatic requests carry `Authorization: Bearer <token>` and `x-graphit-auth-origin:
runtime | local | role` (see [Auth and Broker](auth-and-broker.md)). HTTP errors use the same
`{error:{code,message}}` body as MCP.

## MCP catalogue

`agent_catalog.rs` is the one tool catalogue. Each entry has a name, what the caller needs
(`Read(module)`, `AnyRead`, `WriteMemory`, `WriteTask`, `NoteTask`, `WriteHub`, `InspectGit`), an input type
(the schema is derived from it with schemars and arguments are parsed strictly), a description
and the surfaces that serve it:

| Surface | Endpoint | Tools |
|---|---|---|
| Root | `/mcp` | 29 tools, those of enabled modules ([MCP tools](../guides/mcp_tools_reference.md)) |
| Role | `/roles/mcp` | per role: Scout 19, Tracker 16 (with `graphit_git`), Scribe 14 |
| Live | `/api/live/sessions/{id}/turns/{turn}/mcp` | search, AST search/query/schema/source, Knowledge search/get/list, Answer search/get, projects |

`search` (`unified_search.rs`) is the one tool that calls others: each surface implements its
`Caller` over its own catalogue dispatch (Root `source_server/unified_search.rs`, Role
`role_tool_server/search.rs`, Live `live_agent_tools.rs`, Broker web MCP and UI through
`broker_response`), the legs run concurrently under one deadline, and their rankings are fused
with `graphit_core::rank::rrf` (k = 60), the same fusion Memory's hybrid search uses.

Every tool takes one `project?` selector (`agent_catalog::resolve_project`): project ID, name,
absolute directory or installed context `id@version`. Results are encoded as TOON
(`mcp_output.rs`); errors are `{error:{code,message}}`; list cursors are opaque strings
(`graphit_core::opaque_cursor`). The generated input schemas are checked into
`docs/reference/mcp-input-schemas.json` (regenerate with `GRAPHIT_UPDATE_MCP_SCHEMAS=1` on the
Root catalogue test).

**stdio proxy.** `graphit mcp` (`mcp_source.rs`) is what agent hosts launch. It ensures the
daemon runs, connects to `/mcp` with the runtime key, and forwards calls, filling `project` with
the checkout it was started in. With `GRAPHIT_ROLE_*` variables set it acts as the role proxy
instead (`role_proxy.rs`).

## Agent integration

Instruction text lives in `templates/agent-instructions/` and is compiled in by
`crates/graphit-runtime`, which renders it with MiniJinja (tool names are `{{ mcp_tool_* }}`
variables, so a renamed brand or tool changes every text at once).
Overrides are looked up in `.graphit/rules/`, then `<global>/rules/`, then Hub bundles, then the
built-in text.

`graphit sync` writes, per agent host, the module skills, the Coordinator instructions, the MCP
registration and the context hooks; host file locations come from `graphit-hub` adapters
(`adapter.rs`, `native/binding.rs`). Files written into a checkout are recorded with their hash
(artifact store), so later syncs detect user edits instead of overwriting them.

Hosts call the hidden `graphit _session-hook --engine <host> --event <event>`, which asks the
daemon (`source_server/project_hook.rs`) for mandatory memory, the open task session and project
notices, encoded in the host's hook format (`graphit-runtime/src/output.rs`). Stop events only
request a rescan.

**Helper agents.** Scout, Tracker and Scribe (`graphit-runtime/src/roles.rs`,
`graphit-app/src/managed_roles*`) are installed with `graphit roles install` and run through
`graphit roles run`. A run gets a short-lived role credential and talks to `/roles/mcp`.

**Live search.** The UI's Live search runs an agent CLI over one or more systems and streams its
steps to the browser. On a local daemon (`live_local.rs`, routes in `source_server/local_ui/live.rs`)
the systems are the daemon's projects, plus any Hub contexts the request names: each question runs
the default agent read-only (`graphit-ai` `agent::run`) with `graphit mcp` as its only MCP server
and only the read-only catalogue tools allowed, so the agent reads code, docs, memories, tasks and
sessions of the chosen systems and changes nothing. Its instructions (the `live-search` feature
template) say how to combine the modules and to cite records as `graphit:` links, which the UI
opens in the right area and project. Sessions live in daemon memory and end on restart. With a
Broker account (`browser_auth/live*.rs`, `knowledge_live/`) the sources are Hub contexts, read by a
Hub agent on the default agent with the Live catalogue (`graphit mcp --live-user`), and sessions
are kept in the user's store.

A Live source can also be a release **published but not installed**: a selection with
`source: "published"`, `instance_id` the Broker provider and `project_id` the producing project.
It is resolved from that provider's catalogue with the user's own HubRead
(`remote_native_mount::Selection::select`) and read from Broker storage for the request; nothing is
installed and it never falls back to an installed copy. The AST and Knowledge MCP tools take the
same location as `project: "id@version"` plus `published: {provider, producer}`, so connected
agents read it too. The UI hands a release over with
`/live?hub=<type>:<id>@<version>[&provider=<provider>&producer=<project id>]`.

## Web UI

`ui/` is a React app (React 19, Vite, TypeScript, Tailwind, Radix, react-router, React Query,
zod, react-i18next) built into one self-contained `index.html` (scripts, styles and fonts inlined)
and committed under `crates/graphit-app/assets/ui/`; `foreground_ui.rs` embeds it and serves it at
`/now`, `/work[/sessions|tasks/{id}]`, `/code[/symbol/{key}]`, `/memory[/{scope}/{id}]`,
`/docs[/{slug}]`, `/live[/{session}]`, `/hub[/{section}]` and `/status` (`/` redirects to `/now`). Visual rules:
[design system](../specs/design_system.md).

In local mode (`source_server/local_ui.rs`) the UI's same-origin loopback requests run with the
daemon's own credential; with a Broker account, requests go through the cookie-authenticated
routers in `browser_auth/`. Besides the module operations (`/api/{tasks,memory,user-memory,
knowledge,ast,hub,live}/…`), the UI uses:

| Route | Purpose |
|---|---|
| `GET /api/capabilities` | mode (`local`/`broker`) and the features on (`hub`, `live` when an agent CLI Live can drive is installed, `ask`, `dream`, `status`, `task_write`, `memory_write`, `semantic_search`); the UI hides what is off |
| `GET /api/status` | daemon pid, state and version; configured local models with the last observed outcome and device per slot |
| `POST /api/index/status`, `/api/index/run` | a project's index phases, and a rescan request |
| `POST /api/dream/status` | Dream settings and whether its worker is attached |
| `POST /api/tasks/save`, `/api/tasks/note` | status, flag, note or progress on an existing task or session (`graphit_task_save`/`_note`) |
| `POST /api/now/web/snapshot` | Now sections; each active session carries its `progress_summary` and `next_step` |
| `POST /api/ast/symbol` | one symbol by entity key |
| `POST /api/ast/impact` | what reaches a symbol (or what it reaches) within 1–3 hops of calls and references |
| `POST /api/knowledge/lint` | docs health findings |
| `POST /api/search` | [unified search](../guides/search.md): the body is the `graphit_search` input; each leg runs as the signed-in user's (or, locally, the daemon's) own call to its module, so an unreadable module is reported as `skipped`. Local: `source_server/unified_search.rs`; Broker: `browser_auth/search.rs` |
| `GET /api/live/agents` | local: the agent CLIs found on this machine that Live can drive, with their models |
| `GET`/`POST /api/live/sessions`, `GET /api/live/sessions/{id}` | list, start (sources, agent, model, first question) and read Live searches |
| `POST /api/live/sessions/{id}/messages`, `/cancel`, `/close` | follow-up question, stop the running turn, end the search |
| `GET /api/live/sessions/{id}/events` | server-sent events: `opened`, then each transcript `event`, then `closed` |
| `POST /api/answers/refine` | start a [refinement](../guides/answers.md#refining-an-answer) of an Answer: `{selection?, input: {id, scope?, intent, instruction, quote?, revision?, turn_id?}}`; answers its status (`202` while it runs). A repeated `turn_id` rejoins the refinement; another running on the same Answer is refused with `409 answer_busy` |
| `GET /api/answers/refine/{turn_id}/events[?sequence=N]` | server-sent events of a refinement: `opened` with its status, each progress `event` (Live wire events, ending with `refined`, `turn_done` and `state`), then `closed` with the final status (`revision` and `reply`, or `error`) |
| `POST /api/ast/imported/{search,source,query,…}`, `/api/knowledge/imported/{heads,search,page}` | Broker: read an installed code index or docs set (`source: {id, version}`); with `published: {provider, producer}` (beside `source` in AST reads, beside `source` in the Knowledge `input`) the release is resolved from the provider's catalog with the user's HubRead service and read straight from storage, without installing it (`remote_native_mount/published.rs`) |
| `POST /api/hub/remote/{projects,search}`, `/api/hub/files/{install,update,remove,forget,content,publish}`, `/api/hub/authored/*`, `/api/hub/upload`, `/api/hub/unpublish` | Broker: the Hub area (publishers and their catalogue, FILE lifecycle and file reads, project resources, package upload, catalog retraction) |
| `GET /auth/providers`, `POST /auth/login`, `GET /auth/callback`, `GET /auth/session`, `POST /auth/logout` | Broker: the sign-in page lists the providers, `login` answers the Broker `authorization_url`, the callback sets the session cookie and returns to `/` |

Replies that mention actor ids (task owners and history, comments, memory authors, Now items)
carry an `actors` map: `{id: {name, kind: person|agent|unknown}}`. The runtime key's actor is
"Local agents"; the active Local profile is its user; others get a short stable label.

## Adding things

- **CLI command** — a variant in `cli.rs` (or a struct in `cli_catalog.rs` if it maps to a catalogue
  tool), routed in `dispatch()`.
- **Agent tool** — an `Entry` and input type in `agent_catalog.rs`, its handler in
  `source_server/agent_calls.rs` (and `role_tool_server/catalog.rs` for roles), then regenerate the
  schema file. CLI-only tools go in `ADMIN_TOOLS` in `source_server.rs`.
- **Browser route** — a router under `browser_auth/` (Broker mode), the mapping in
  `source_server/local_ui.rs` or a handler in `local_ui/api.rs` (local mode), a feature flag in
  `/api/capabilities` when it exists in only one mode, and new SPA paths in `foreground_ui.rs`.
