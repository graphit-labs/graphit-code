# Servers and CLI

`crates/graphit-app` composes everything into the `graphit` binary. This page covers the CLI, the
daemon's HTTP listener, the MCP servers and how to add to them.

## CLI

`src/main.rs` → `src/cli.rs` (clap derive). Global flags: `--json`, `-c/--config KEY=VALUE`,
`--non-interactive`, `--project-version`, `--global-dir`.

| Group | Commands | Module |
|---|---|---|
| Setup | `init`, `remove`, `uninstall`, `sync`, `skills sync`, `self-update`, `config` | `setup.rs`, `lifecycle.rs`, `sync_entry.rs`, `self_update.rs`, `config_entry.rs` |
| Auth | `provider`, `account`, `login`, `logout`, `refresh` | `auth_cli/` |
| Daemon / UI | `daemon {foreground,start,stop,restart,status,install,login,uninstall}`, `ui`, `tray`, `projects`, `index {status,run}` | `service_entry.rs`, `ui_entry.rs`, `foreground_project_control.rs`, `index_entry.rs` |
| AST | `ast {source, search, query, schema, sample, neighborhood, imports, export}` | `ast_source.rs`, `graph_entry.rs`, `ast_export_entry.rs` |
| Knowledge | `knowledge {list, lint, ask, search, source, log, export}` | `knowledge_*_entry.rs` |
| Records | `task ...`, `memory ...`, `references ...`, `git {install,sync,remove,snapshot,restore,hook}` | `task_entry/`, `memory_entry.rs`, `references_entry.rs`, `git_records.rs` |
| Hub | `hub ...`, `package {install,export,inspect}`, `models {install,select}` | `hub_publish.rs`, `package.rs`, `models.rs` |
| Agents | `mcp [--role \| --live-user]`, `roles {install,sync,run}`, `hooks {install,remove}`, `coordinator {install,remove}`, `now` | `mcp_source.rs`, `managed_roles/`, `project_hook_install/`, `project_coordinator_install.rs`, `now_entry.rs` |
| Hidden | `_session-hook`, `_git-hook-input` | `session_hook_entry/`, `git_hook_commands.rs` |

`dispatch()` routes commands in two groups:

- **In-process** (no daemon): `config`, auth, `init`/`remove`/`uninstall`, `self-update`,
  `models`, `ui`, `tray`, daemon control and most `package` operations.
- **Daemon clients**: everything else resolves the project, calls `ensure_source()` to start the
  daemon if needed, and then talks to it — usually as an MCP client of `/mcp`
  (`ast_source::connect_source`, headers from `ast_source::runtime_headers`), sometimes via HTTP
  (`/api/records/native/{op}` for Memory, `/admin/*` for roles, hooks, projects, packages).

The exact option tree is generated in the [CLI reference](../reference/cli.md).

## HTTP listener

One HTTP/1 listener per daemon (`source_server.rs::serve_composed`), loopback by default.

| Route | Owner | Auth |
|---|---|---|
| `/mcp` | `SourceServer` (Root MCP, rmcp Streamable HTTP) | runtime or local bearer |
| `/roles/mcp` | `RoleToolServer` | role bearer |
| `/admin/daemon`, `/admin/auth`, `/admin/projects`, `/admin/packages/install`, `/admin/roles[/run]`, `/admin/hooks`, `/admin/coordinator` | `daemon_control`, `admin_auth`, `foreground_project_control`, `native_install_http`, `managed_roles::http` | runtime bearer |
| `/api/tasks/native/{op}`, `/api/records/native/{op}`, `/api/git/records` | `TaskServer::native_router` | runtime/local/role |
| `/api/graphs/*` | `graph_server` | runtime/local |
| `/api/now/subscribe` | Now service (NDJSON) | runtime/local |
| `/auth/*`, `/api/{tasks,memory,user-memory,knowledge,ast,hub,live,now/web,daemon}/*` | `browser_auth/` | browser session |
| SPA routes (`/task/...`, `/ast/...`, `/hub/...`, ...) | `foreground_ui.rs` | — |

Programmatic requests carry `Authorization: Bearer <token>` and exactly one
`x-graphit-auth-origin: runtime | local | role` header. See [Auth](auth-and-broker.md) for what each
origin means, and [UI](ui.md#browser-modes) for the two browser modes.

## MCP servers

There is one MCP implementation per audience, all built on `rmcp` 3.5.1:

| Server | Endpoint | Client | Catalogue |
|---|---|---|---|
| Root | `/mcp` | `graphit mcp` stdio proxy used by agent hosts; CLI | `source_server/*` + `task_server/catalog.rs` + `graph_server.rs` |
| Role | `/roles/mcp` | `graphit mcp --role` inside a managed role run | `role_tool_server/catalog.rs`, filtered per grant |
| Live | `/api/live/sessions/{id}/turns/{turn}/mcp` | `graphit mcp --live-user` inside a Live investigation | `live_agent_tools.rs` (knowledge + optional AST tools) |

### stdio proxy

`graphit mcp` (`mcp_source.rs`, `SourceProxy`) is what agent hosts register:

1. Ensure the daemon is running and the checkout is maintained.
2. Connect to `/mcp` with the runtime key; fetch `tools/list` once.
3. Serve MCP on stdin/stdout, forwarding each call and injecting the captured `project_dir` and
   project version (except for user/global-scoped calls).

Closing stdin ends that client only. With any `GRAPHIT_ROLE_*` variable set, the binary refuses
Root mode and acts as the role proxy (`role_proxy.rs`, `GRAPHIT_ROLE_BEARER`,
`GRAPHIT_ROLE_REFERENCE`, ...); it never falls back to the runtime key.

### Tool catalogue

> **Being simplified.** The current Root catalogue has ~75 tools (Task alone ~30, plus per-
> module Hub, Knowledge, Memory, AST and project tools), and Role/Live have separate catalogues.
> The planned contract reduces this to ~22 tools in one catalogue filtered by the caller's
> permissions. The generated schemas in
> [mcp-input-schemas.json](../reference/mcp-input-schemas.json) are the source of truth for the
> current wire format.

Tools are defined per domain module: each `source_server/<name>.rs` exports a `TOOL` name, a
`definition()` (JSON schema) and a `call()`. Names are brand-derived (`graphit_<module>_<op>`).

### Output format

`mcp_output.rs` adds an `ai_optimized` boolean (default `true`) to every tool schema. `true` →
the structured result is encoded as TOON text (`toon-format` crate) without a
duplicate `structuredContent`; `false` → JSON. Source-reading tools return raw text. CLI calls
always request JSON. Encoding failures become an `isError` result.

## HTTP client and CORS

`graphit-http` provides the only outbound HTTP stack:

- `BoundedClient` (reqwest + rustls) — pinned to one origin, plain HTTP only for loopback, no
  ambient proxy, no redirects, body/header/URL/in-flight limits; reports whether a request was
  actually sent (`NetworkEffect`) so callers can tell "not sent" from "may have applied".
- `WebSocketClient` — same rules, used by the Now publisher/subscriber.
- `cors.rs` — `Disabled | LoopbackHttp | Any | Exact` origins, never credentialed.

## Adding things

**CLI command**
1. Add a variant in `cli.rs` (`Command` or a nested enum) pointing at `<x>_entry::Arguments`.
2. Route it in `dispatch()`: in-process early return, or project resolution + `ensure_source`
   + the entry's `run`.

**Root MCP tool**
1. Create `source_server/<name>.rs` with `TOOL`, `definition()`, `call()`.
2. Register it in `source_server.rs` in `get_tool`, `list_tools` and `call_unformatted`.
   (Task operations go in `task_server/catalog.rs::OPERATIONS`; graph tools in
   `graph_server.rs::tool_definitions`.)
3. To expose it to roles, add an `Operation` and permission in `role_tool_server/catalog.rs`.
4. Regenerate `docs/reference/mcp-input-schemas.json` by running the schema test with
   `GRAPHIT_UPDATE_MCP_SCHEMAS=1` (`root_and_stdio_announce_and_execute_actual_record_operations`).

**HTTP route**
- Admin: add to the component's `router()`; it is merged in `serve_composed`.
- Browser: add a router under `browser_auth/` (Broker mode) **and** the path mapping in
  `source_server/local_ui.rs` (local mode); new SPA pages also need a route in
  `foreground_ui.rs`.
