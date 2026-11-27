# UI

The browser UI is a React single-page app in `ui/`, built into one self-contained `index.html`
and embedded in the `graphit` binary. It is served by the daemon; there is no separate web server
or browser-side database. Visual rules are in the [design system](../specs/design_system.md).

## Stack

React 19, TypeScript, Vite 6 with `vite-plugin-singlefile` (all JS/CSS inlined), Tailwind 3 with
semantic CSS variables, Radix UI primitives, react-router 7 (`BrowserRouter`), zustand 5 for
global state, d3 / force-graph for graph views, react-markdown + remark-gfm. Tests: Vitest +
Testing Library (jsdom). Lint: ESLint.

```text
ui/src/
├── App.tsx              routes
├── api/                 typed clients per domain (task, nativeMemory, nativeKnowledge, nativeAst,
│                        hub, hubNative, live, now, daemon, dream, ...), client.ts = fetch wrapper
├── components/<domain>/ pages and widgets: task, memory, wiki, ast, hub, live, system, daemon, dream
├── components/layout/   AppShell, Sidebar, WorkspaceSelectors, WorkspaceRefresh
├── components/shared/   EngineeringUI primitives, ModalPortal, Toast, Markdown rendering
├── store/appStore.ts    selected project / version / agent, provider mode
├── hooks/, lib/         theme, toast, project scope/version helpers
└── index.css            design tokens (light/dark)
```

## Routes

| Route | Page (under `components/`) |
|---|---|
| `/workspace` | `system/WorkspacePage.tsx` |
| `/task/gantt`, `/task/explorer[/:taskId]`, `/task/sessions[/:sessionId]` | `task/TaskGanttPage.tsx`, `task/TaskExplorerPage.tsx`, `task/SessionExplorerPage.tsx` |
| `/ast/contexts`, `/ast/explorer[/:contextId]` | `ast/ContextsPage.tsx`, `ast/ExplorerPage.tsx` (search, Cypher Query lab, relationship map, source) |
| `/knowledge/contexts`, `/knowledge/explorer` | `wiki/WikiContextsPage.tsx`, `wiki/WikiExplorerPage.tsx` |
| `/memory/explorer[/:scopeId[/:memoryId]]` | `memory/MemoryExplorerPage.tsx` (project and personal scopes) |
| `/hub/installed`, `/hub/registry`, `/hub/local`, `/hub/upload` | `hub/` |
| `/live` | `live/LiveSearchPage.tsx` (feature-gated) |
| `/system/ecosystem`, `/system/daemon`, `/system/dream` | `system/EcosystemDashboard.tsx`, `daemon/DaemonDashboard.tsx`, `dream/DreamDashboard.tsx` |

`/` and `/task` redirect to `/task/gantt`; `/wiki` redirects to Live or Knowledge. The server
returns `index.html` only for an explicit list of SPA paths (`graphit-app/src/foreground_ui.rs`),
so a new top-level route must be added there too.

Global context (project, version, agent) is owned by `WorkspaceSelectors` in the shared header;
pages read it from the store and register their loaders with the shared Refresh action. Record
URLs carry `project_id` and `project_version`.

## Browser modes

`graphit-app/src/source_server/local_ui.rs` picks the mode from the active auth profile:

- **Local** (Local provider or none): requests to the UI API paths are accepted only from
  loopback with matching `Host`/`Origin`, `sec-fetch-site: same-origin` and, for POST,
  `X-Graphit-Request: ui`. The daemon executes them server-side with its runtime credential,
  mapping `/api/<domain>/<op>` to the native operations.
- **Broker**: requests go to the cookie-authenticated routers in `browser_auth/`
  (`/auth/login` → OIDC → `__Host-graphit_session`), which authorize per user and project.

The UI code is identical in both modes; `api/client.ts` adds the `X-Graphit-Request` header and
handles SSE (`text/event-stream`) for streaming endpoints (Knowledge Ask, Live).

## Build and embedding

- `make ui` → `scripts/build-rust-ui.mjs`: `npm --prefix ui run build`, then copies
  `ui/dist/{index.html,logo.svg,favicon.svg}` into `crates/graphit-app/assets/ui/`.
- Those three files are **committed**; `foreground_ui.rs` embeds them with `include_bytes!`, so a
  Rust build needs no Node. CI rebuilds them and fails if the committed copy differs — rebuild
  and commit them whenever `ui/` changes.
- `make ui-dev` runs the Vite dev server on port 5173, proxying `/api` to
  `http://localhost:8100`; start the daemon with `mcp.port=8100` (e.g.
  `GRAPHIT_MCP__PORT=8100`) to use it.
- `graphit ui` starts the daemon if needed and opens the browser at the daemon address.
