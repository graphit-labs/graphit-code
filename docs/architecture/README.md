# Architecture

Graphit is a local-first context service for coding agents. One per-user daemon indexes the
projects you work in and serves them to agents (MCP), to the `graphit` CLI and to a browser UI.

```mermaid
flowchart LR
    Agent[Agent host] -- stdio MCP --> Proxy[graphit mcp]
    Hooks[Agent / Git hooks] --> CLI[graphit CLI]
    Proxy -- HTTP /mcp --> Daemon
    CLI -- HTTP /mcp, /admin, /api --> Daemon
    Browser[Web UI] -- HTTP /api, /auth --> Daemon
    subgraph Daemon[graphit daemon, one per installation]
      Server[HTTP listener]
      Jobs[watchers, indexing, embeddings]
    end
    Daemon --> Model[graphit-model-server]
    Daemon --> Tools[agent CLIs, Docker SCIP indexers]
    Daemon --> Store[(~/.graphit: Lance datasets, graph shards)]
    Daemon -. optional .-> Broker[Graphit Broker]
```

The release ships two executables: `graphit` (CLI, daemon, MCP proxy, hooks, tray) and
`graphit-model-server` (local embedding and rerank inference).

## Crates

| Crate | Responsibility |
|---|---|
| `graphit-core` | brand, paths, project identity, config layers, inventory and versions, locks, atomic files, artifact store, Git hook registry |
| `graphit-fs`, `graphit-process`, `graphit-http` | platform file operations, owned child processes, bounded HTTP client |
| `graphit-auth` | providers and profiles, Broker OAuth, token verification, role credentials, permissions |
| `graphit-data` | Lance datasets and branches, knowledge index, Icebug graph files, S3 URIs |
| `graphit-ast` | parsers, language profiles, SCIP, code graph, corpus, Cypher bridge |
| `graphit-knowledge` | documentation selection, compilation, search, lint, export |
| `graphit-records` | Task and Memory stores, Git record snapshots |
| `graphit-ai` | agent CLI adapters, embedding and rerank providers, GGUF bindings |
| `graphit-hub` | artifact types, agent host adapters, installation registry, native packages |
| `graphit-runtime` | rendering of agent instructions, skills, roles and hooks |
| `graphit-daemon` | OS service, project supervisors, watchers, model server, Dream, Now |
| `graphit-app` | composition: CLI, daemon, HTTP/MCP servers, browser auth, embedded UI |
| `ui/` | React app embedded in the binary |
| `xtask/` | build wrapper (native deps), test runner, safety audit |

## Pages

- [Records](records.md) — Task and Memory storage, Git snapshots, Dream.
- [Servers and CLI](servers-and-cli.md) — CLI, HTTP routes, MCP catalogue, agent integration, UI.
- [Storage layout](storage_layout.md) — directories, Lance datasets, code graph, S3, packages.
- [AST storage study](ast_storage_study.md) — code graph size and query cost measured, Lance prototype, recommendation.
- [Auth and Broker](auth-and-broker.md) — profiles, credentials, permissions, Broker services.
- [Process and daemon](process-and-daemon.md) — daemon lifecycle, indexing, model server, agent CLIs.
- [Development](../development/README.md) and [design system](../specs/design_system.md).
