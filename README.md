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
  <a href="#first-run">First run</a> ·
  <a href="docs/README.md">Documentation</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

![Graphit Code tracing incoming and outgoing calls around Checkout](docs/site/assets/code-investigation.jpg)

*Relationship map of a fictional demo project: calls into and out of `Checkout`, with the indexed source one click away.*

## What it is

Graphit Code gives your coding agent a durable, queryable picture of your project. It runs a
local daemon that indexes your code and documentation, keeps memory and work tracking between
sessions, and exposes all of it to agents through MCP, a CLI and a web UI.

| Module | What you get |
|---|---|
| **AST** | A code graph of 40+ languages: ranked search, Cypher queries over calls/imports/inheritance, exact source reads |
| **Knowledge** | Your `docs/` and README compiled into a searchable wiki, with source links and history |
| **Memory** | Facts, decisions and corrections that survive the session, per project or per user |
| **Task** | Sessions and tasks that agents create, track, hand off and complete |
| **Hub** | Share skills, agents, rules, MCP servers, language profiles and indexed code/docs between projects and teams |
| **Observatory** | A web UI over the same data: code map, wiki, memory, tasks, Gantt, daemon status |

It works with Codex, Claude Code, Cursor, Kiro, OpenCode, Antigravity, Qwen Code and Kimi Code,
and with any MCP client. Everything stays on your machine unless you configure S3 or a Graphit
Broker for team sharing.

## Install

Release builds are available for Linux x86-64, macOS Apple Silicon and Windows x86-64.

```bash
# Linux or macOS
curl -fsSL https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.sh | sh
```

```powershell
# Windows PowerShell
irm https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.ps1 | iex
```

The installer verifies the checksum and installs `graphit`, `graphit-model-server` and the
`graphit-runtime` assets together. Add the reported directory to your `PATH`. Use
`--version <tag>` / `--dir <path>` (`-Version` / `-Dir` in PowerShell) to pin a release or choose
a location. Update later with `graphit self-update`.

## First run

```bash
cd your-project
graphit init                      # Codex by default; e.g. --agent claude, --agent cursor
graphit daemon status
```

`init` creates `.graphit/project.json`, starts the background daemon, begins indexing, and
writes the agent's MCP configuration, instructions and hooks. Open a new agent session (some
agents ask you to trust the new hooks first — see [Agent integration](docs/guides/agents-integration.md)).

Optional, for semantic search (about 560 MB download):

```bash
graphit models install embeddinggemma2
```

Then try it yourself:

```bash
graphit ast search "checkout" --mode fts
graphit knowledge search "configuration"
graphit ui
```

Full walkthrough: [Getting started](docs/guides/getting-started.md).

## Feature tour

**Find code, then prove relationships.** Search ranks candidates; Cypher answers structural
questions; `source` reads only the lines you need.

```bash
graphit ast query "MATCH (a:Function)-[:CALLS]->(b:Function) WHERE b.name = 'RunSync' RETURN DISTINCT a.name"
graphit ast source src/sync.rs --pattern "fn run_sync" --after 20
```

→ [Code investigation](docs/guides/code-investigation.md)

**Search your documentation as a wiki.** Graphit watches `docs/` and the README and keeps the wiki
current.

```bash
graphit knowledge search "retry policy"
graphit knowledge source <slug-from-search> --head 40
```

→ [Knowledge](docs/guides/knowledge.md)

**Remember across sessions.** Agents save decisions and corrections; you can browse and edit them.

```bash
graphit memory search "release process"
graphit memory list --scope user
```

→ [Memory](docs/guides/memory.md)

**Track agent work.** A session captures a request; tasks break it down and record progress, so a
new agent (or a new day) can pick up where the last one stopped.

```bash
graphit task session-heads
```

→ [Tasks](docs/guides/tasks.md)

**Share what works.** Publish a skill, agent profile or an indexed codebase to the Hub and install
it in another project.

```bash
graphit hub list --global
```

→ [Hub](docs/guides/hub.md)

![Knowledge reader showing a contract page with its source and references](docs/site/assets/code-knowledge.jpg)

## Run as a team server

The container image runs the daemon with MCP and the web UI on port 8081:

```bash
docker volume create graphit-global
docker run -d --name graphit -p 127.0.0.1:8081:8081 \
  -v graphit-global:/home/graphit/.graphit \
  ghcr.io/graphit-labs/graphit-code:latest
```

→ [Remote sharing](docs/guides/remote-sharing.md) covers S3 storage, Graphit Broker sign-in and
HTTP MCP.

## Documentation

- [Getting started](docs/guides/getting-started.md)
- [Configuration](docs/guides/configuration.md) and [key reference](docs/reference/configuration-keys.md)
- [Agent integration](docs/guides/agents-integration.md)
- [CLI reference](docs/reference/cli.md)
- [Troubleshooting](docs/guides/troubleshooting.md)
- [All documentation](docs/README.md)

## Build from source

See [CONTRIBUTING.md](CONTRIBUTING.md). In short: the pinned Rust toolchain, Node.js 22, Make,
CMake and a C++20 compiler, then `make build`.

## Status and license

Graphit Code is under active development; commands and storage formats can change between
releases. Use the documentation from the same release as your binary.

Licensed under the [MIT License](LICENSE). If Graphit helps your workflow, consider
[sponsoring its development](https://github.com/sponsors/lainosantos).
