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

Programmatic requests carry `Authorization: Bearer <token>` and `x-graphit-auth-origin:
runtime | local | role` (see [Auth and Broker](auth-and-broker.md)). HTTP errors use the same
`{error:{code,message}}` body as MCP.

## MCP catalogue

`agent_catalog.rs` is the one tool catalogue. Each entry has a name, what the caller needs
(`Read(module)`, `WriteMemory`, `WriteTask`, `NoteTask`, `WriteHub`, `InspectGit`), an input type
(the schema is derived from it with schemars and arguments are parsed strictly), a description
and the surfaces that serve it:

| Surface | Endpoint | Tools |
|---|---|---|
| Root | `/mcp` | 23 tools, those of enabled modules ([MCP tools](../guides/mcp_tools_reference.md)) |
| Role | `/roles/mcp` | per role: Scout 16, Tracker 13 (with `graphit_git`), Scribe 9 |
| Live | `/api/live/sessions/{id}/turns/{turn}/mcp` | AST search/query/schema/source, Knowledge search/get/list, projects |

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
`graphit-app/src/managed_roles*`) are installed with `graphit roles sync` and run through
`graphit roles run`. A run gets a short-lived role credential and talks to `/roles/mcp`.

**Live search.** The UI's `/live` page runs an agent CLI with `graphit mcp --live-user` and the
Live catalogue, scoped to the selected installed contexts, and streams its activity to the browser.

## Web UI

`ui/` is a React app (Vite, Tailwind, Radix, react-router, zustand) built into one `index.html`
and committed under `crates/graphit-app/assets/ui/`; `foreground_ui.rs` embeds it. In local mode
(`source_server/local_ui.rs`) the UI's same-origin loopback requests run with the daemon's own
credential; with a Broker account, requests go through the cookie-authenticated routers in
`browser_auth/`. Routes: `/workspace`, `/task/*`, `/ast/*`, `/knowledge/*`, `/memory/*`, `/hub/*`,
`/live`, `/system/*`. Visual rules: [design system](../specs/design_system.md).

## Adding things

- **CLI command** — a variant in `cli.rs` (or a struct in `cli_catalog.rs` if it maps to a catalogue
  tool), routed in `dispatch()`.
- **Agent tool** — an `Entry` and input type in `agent_catalog.rs`, its handler in
  `source_server/agent_calls.rs` (and `role_tool_server/catalog.rs` for roles), then regenerate the
  schema file. CLI-only tools go in `ADMIN_TOOLS` in `source_server.rs`.
- **Browser route** — a router under `browser_auth/` (Broker mode), the mapping in
  `source_server/local_ui.rs` (local mode), and new SPA paths in `foreground_ui.rs`.
