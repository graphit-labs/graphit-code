<p align="center">
  <img src="docs/site/assets/logo.svg" width="72" height="72" alt="Graphit Code">
</p>

<h1 align="center">Graphit Code</h1>

<p align="center"><strong>Local-first context for AI coding agents.</strong></p>

<p align="center">
  <a href="https://github.com/graphit-labs/graphit-code/releases/latest"><img src="https://img.shields.io/github/v/release/graphit-labs/graphit-code?style=flat-square&color=b9fb63&labelColor=101311" alt="Latest release"></a>
  <a href="https://github.com/graphit-labs/graphit-code/actions"><img src="https://img.shields.io/github/actions/workflow/status/graphit-labs/graphit-code/release.yml?style=flat-square&labelColor=101311" alt="Build status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/graphit-labs/graphit-code?style=flat-square&labelColor=101311" alt="MIT license"></a>
  <a href="https://github.com/sponsors/lainosantos"><img src="https://img.shields.io/badge/Sponsor-Graphit-db61a2?style=flat-square&logo=github-sponsors&labelColor=101311" alt="Sponsor Graphit"></a>
</p>

<p align="center">
  <a href="https://graphit-labs.github.io/graphit-code">Website</a> ·
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

![Graphit Code showing the Checkout function with its callers, the code it calls and its impact](docs/site/assets/code-investigation.jpg)

## What it is

Graphit Code gives your coding agent a durable, queryable picture of your project. A local daemon
indexes your code and docs and keeps memory and work tracking between sessions; agents reach it
through MCP, you through a CLI and a web UI.

| Module | What you get |
|---|---|
| **AST** | a code graph of 40+ languages: ranked search, Cypher over calls, imports and inheritance, exact source reads |
| **Knowledge** | your `docs/` and README as a searchable wiki you can ask questions of |
| **Memory** | facts, decisions and corrections that survive the session, per project or per user |
| **Task** | sessions and tasks that agents create, track, hand off and finish |
| **Hub** | share skills, agents, rules, MCP servers and indexed code or docs between projects |

It works with Codex, Claude Code, Cursor, Kiro, OpenCode, Antigravity, Qwen Code, Kimi Code and any
MCP client. Everything stays on your machine unless you add S3 storage or a Graphit Broker.

## Install

Release builds exist for Linux x86-64, macOS Apple Silicon and Windows x86-64.

```bash
curl -fsSL https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.ps1 | iex
```

The installer verifies the checksum and installs `graphit`, `graphit-model-server` and the
`graphit-runtime` assets together; add the reported folder to your `PATH`. Update with
`graphit self-update`.

## Quick start

```bash
cd your-project
graphit init                      # your default agent (OpenCode if none); --agent claude, cursor, …
graphit daemon status
```

`init` creates `.graphit/project.json`, starts the daemon, begins indexing and installs the
agent's MCP server, instructions and hooks. Open a new agent session and ask it about your code.

Try it yourself:

```bash
graphit ast search "checkout" --mode fts
graphit ast query "MATCH (a:Function)-[:CALLS]->(b:Function) WHERE b.name = 'Checkout' RETURN DISTINCT a.name"
graphit knowledge search "configuration"
graphit memory save --title "Release from main only" --classification decision --body "..."
graphit task find --kind session --status open
graphit ui
```

Semantic search: without a Broker the daemon downloads the local models (EmbeddingGemma and the
BGE reranker, about 1.7 GB) in the background on first start; `graphit models` shows progress.

## Documentation

- [Getting started](docs/guides/getting-started.md) and [agent integration](docs/guides/agents-integration.md)
- [Code investigation](docs/guides/code-investigation.md), [Knowledge](docs/guides/knowledge.md),
  [Memory](docs/guides/memory.md), [Tasks](docs/guides/tasks.md), [Hub](docs/guides/hub.md),
  [Service mesh](docs/guides/mesh.md)
- [MCP tools](docs/guides/mcp_tools_reference.md), [CLI reference](docs/reference/cli.md),
  [Configuration](docs/guides/configuration.md)
- [Remote sharing and team server](docs/guides/remote-sharing.md), [Troubleshooting](docs/guides/troubleshooting.md)
- [All documentation](docs/README.md)

## Build from source

See [CONTRIBUTING.md](CONTRIBUTING.md): the pinned Rust toolchain, Node.js 22, Make, CMake and a
C++20 compiler, then `make build`.

## Status and license

Graphit Code is under active development; commands and storage formats can change between
releases, so use the documentation of the release you run. Licensed under the
[MIT License](LICENSE). If Graphit helps you, consider
[sponsoring its development](https://github.com/sponsors/lainosantos).
