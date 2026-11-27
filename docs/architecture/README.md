# Architecture

Graphit is a local-first context service for coding agents. One per-user daemon indexes the
projects you work in and serves them to agents (MCP), to the `graphit` CLI and to a browser UI:

- **AST** — a code graph and searchable symbol corpus built with Tree-sitter, ANTLR and SCIP,
  queried with full-text/vector search and Cypher (embedded Ladybug graph engine).
- **Knowledge** — the project's Markdown documentation compiled into a searchable wiki.
- **Memory** — durable facts, decisions and conventions, per project or per user.
- **Task** — sessions and tasks that agents plan, execute and hand off.
- **Hub** — packaging, publication and installation of agent artifacts (skills, agents, rules,
  MCP configs) and of indexed AST/Knowledge contexts.

Everything is stored under a private global directory (`~/.graphit`), mostly as Lance datasets.
Optionally a **Graphit Broker** (separate repository) supplies OIDC identity, shared S3 storage,
hosted embeddings/rerank and a live presence feed.

## Process topology

```mermaid
flowchart LR
    Agent[Agent host<br/>Claude Code, Codex, ...] -- stdio MCP --> Proxy[graphit mcp]
    Hooks[Agent / Git hooks] --> CLI
    CLI[graphit CLI] -- HTTP /mcp, /admin, /api --> Daemon
    Proxy -- Streamable HTTP /mcp --> Daemon
    Browser[React UI] -- HTTP /api, /auth --> Daemon
    subgraph Daemon[graphit daemon - one per installation]
      Server[HTTP listener: MCP + admin + browser APIs]
      Jobs[Project supervisors, watchers,<br/>indexing and embedding jobs]
    end
    Daemon -- tarpc over loopback TCP --> Model[graphit-model-server<br/>GGUF embeddings / rerank]
    Daemon -- child processes --> Tools[Agent CLIs, Docker SCIP indexers]
    Daemon --> Store[(~/.graphit<br/>Lance datasets, Parquet graph shards)]
    Daemon -. optional .-> Broker[Graphit Broker<br/>OIDC, S3 STS, embeddings, presence]
```

The release ships two executables: `graphit` (CLI, daemon, MCP proxy, hooks, tray) and
`graphit-model-server` (local model inference child). The daemon is started on demand by the CLI
through the OS user service manager (systemd, launchd, Task Scheduler) and listens on loopback.

## Crate map

| Crate | Responsibility | Page |
|---|---|---|
| `graphit-core` | Brand, paths, project identity, config layers, inventory, versions, locks, atomic files, artifact store, Git hooks; no native libraries | [Core and filesystem](core-and-filesystem.md) |
| `graphit-fs` | Platform-specific private files, no-replace rename, links | [Core and filesystem](core-and-filesystem.md) |
| `graphit-process` | Owned child processes: process host, groups/job objects, cancellation, services | [Process and daemon](process-and-daemon.md) |
| `graphit-http` | Bounded HTTP/WebSocket client, CORS layer | [Servers and CLI](servers-and-cli.md) |
| `graphit-daemon` | Daemon building blocks: OS service, project supervisors, watchers, model service, Dream, Now, Broker inventory | [Process and daemon](process-and-daemon.md) |
| `graphit-auth` | `auth.json`, providers/profiles, Broker discovery and OAuth, JWT verification, role credentials, permissions | [Auth and Broker](auth-and-broker.md) |
| `graphit-data` | Lance stores and branches, knowledge index, Icebug graph writer/manifest/readers, S3 URIs | [Storage layout](storage_layout.md), [Graph storage](graph-storage.md) |
| `graphit-ast` | Parsers, profiles, SCIP, semantic graph, live graph, corpus, Cypher bridge | [AST pipeline](ast-pipeline.md) |
| `graphit-knowledge` | Documentation selection, parsing, publication, search, export, lint | [Knowledge](knowledge.md) |
| `graphit-records` | Task and Memory stores, gates, Git record tagging/merge | [Records](records.md) |
| `graphit-ai` | Agent CLI completion adapters, embedding/rerank providers, GGUF bindings, model manifest | [AI](ai.md) |
| `graphit-hub` | Artifact types, host adapters, installation registry, native packages, remote layout | [Hub](hub.md) |
| `graphit-runtime` | Managed roles, instruction/skill/hook templates rendering | [Runtime, roles and hooks](runtime-and-agents.md) |
| `graphit-app` | Composition: CLI, daemon (`ForegroundSource`), HTTP/MCP servers, browser auth, UI assets | [Servers and CLI](servers-and-cli.md) |
| `ui/` | React single-page app embedded in the binary | [UI](ui.md) |
| `xtask/` | Build wrapper (native deps), test runner, safety audit | [Development](../development/README.md) |

Dependency direction is roughly: `core`/`fs`/`process`/`http` → `auth`, `hub`, `data` → `ast`,
`records`, `knowledge`, `ai`, `runtime` → `daemon` → `app`. `graphit-core` is free of native
libraries; native code (Lance, Ladybug, ANTLR C++, llama.cpp) enters through `data`, `ast` and `ai`.

## Request flow

**Agent tool call.** The agent host launches `graphit mcp` (registered in its MCP config by
`graphit sync`). The proxy ensures the daemon is running, reads `<global>/daemon/mcp.json` for the
address and `<global>/daemon/mcp.key` for the runtime bearer, fetches the tool list once, and then
forwards each call to the daemon's `/mcp` endpoint, injecting the current project directory and
version. The daemon resolves the project, checks the credential and dispatches to the tool's
module (AST search, Knowledge search, Task operation, ...). Results are encoded as TOON by default.

**File change.** The daemon's watcher sees a change in a maintained checkout, debounces it
(200 ms) and hands a batch to that checkout's project supervisor. The AST producer reparses the
changed files and republishes them (source row, corpus rows, graph shard, manifest swap); the
Knowledge producer recompiles changed documents. Embeddings are attached later by a background
loop. See [AST pipeline](ast-pipeline.md) and [Knowledge](knowledge.md).

**CLI command.** Most domain commands (`graphit task ...`, `graphit ast query ...`) are thin
MCP or HTTP clients of the daemon. Configuration, auth, install/uninstall and daemon control run
in-process. See [Servers and CLI](servers-and-cli.md).

**Git event.** Git hooks registered in `.git/config` call `graphit git hook <event>`, which tags
the Task and Memory datasets with the commit, restores them on checkout and merges them on merge.
See [Records](records.md).

## Pages

- [Core and filesystem](core-and-filesystem.md) — brand, paths, identity, config, versions, locks.
- [Storage layout](storage_layout.md) — directories, Lance datasets and branches, vectors, S3.
- [Graph storage](graph-storage.md) — Icebug Parquet/CSR shards, manifest, Ladybug queries.
- [Process and daemon](process-and-daemon.md) — daemon lifecycle, supervisors, watchers, model server, Now, Dream.
- [Servers and CLI](servers-and-cli.md) — CLI tree, HTTP routes, MCP servers, output format, extension points.
- [Auth and Broker](auth-and-broker.md) — profiles, credentials, Broker integration, permissions.
- [AST pipeline](ast-pipeline.md) — parsers, profiles, SCIP, indexing and query flow.
- [Knowledge](knowledge.md) — documentation compilation, search, export, Ask.
- [Records](records.md) — Task and Memory storage, Git records, Dream.
- [AI](ai.md) — completion CLIs, embeddings, rerank, local GGUF models.
- [Hub](hub.md) — artifacts, host adapters, installation, publication.
- [Runtime, roles and hooks](runtime-and-agents.md) — instruction templates, managed roles, agent hooks.
- [UI](ui.md) — React app structure, routes, browser modes, embedding.
- [Development](../development/README.md) and [release packaging](../development/native-runtime-packaging.md).
- [Design system](../specs/design_system.md) — visual and interaction reference for the UI.
