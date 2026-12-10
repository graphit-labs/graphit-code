---
title: "Graphit Code documentation"
description: "Index of the user guides, references and technical documentation."
---

# Graphit Code documentation

New here? Start with [Getting started](guides/getting-started.md).

## Guides

| Guide | Read it to… |
|---|---|
| [Getting started](guides/getting-started.md) | install, initialize a project and check that it works |
| [Agent integration](guides/agents-integration.md) | connect Claude Code, Codex, Copilot, Cursor, Antigravity, Kiro and 20 more agents, or any MCP client |
| [Search](guides/search.md) | search tasks, sessions, memories, Answers, docs and code at once, by date or as a timeline |
| [Code investigation (AST)](guides/code-investigation.md) | search code, query the code graph and read source |
| [Knowledge](guides/knowledge.md) | turn your docs into a searchable wiki |
| [Memory](guides/memory.md) | keep decisions and corrections across sessions |
| [Service mesh](guides/mesh.md) | which systems call, publish to, link or read from each other, per version, kept by agents in each system's `.graphit/mesh.yaml`; impact, outage and drift across projects |
| [Answers](guides/answers.md) | keep, fix, search and share explanations, including every Live search answer |
| [Tasks](guides/tasks.md) | track agent work in sessions and tasks |
| [Hub](guides/hub.md) | share skills, agents, rules, MCP servers and indexed contexts |
| [Configuration](guides/configuration.md) | change settings, modules, indexed files and Git hooks |
| [AI models](guides/ai-models.md) | semantic search, reranking, remote APIs, the agent CLI for Live search |
| [Daemon and web UI](guides/daemon-and-ui.md) | run the daemon, open the web UI, list projects |
| [Languages and parsers](guides/languages-and-parsers.md) | languages, grammars, custom indexers and profiles |
| [Remote sharing](guides/remote-sharing.md) | S3, Graphit Broker sign-in, HTTP MCP, container server |
| [Repository indexing workers](guides/indexing-workers.md) | index the repositories a Graphit Broker registers and publish every branch to the Hub |
| [Troubleshooting](guides/troubleshooting.md) | fix common problems |

## Reference

- [MCP tools](guides/mcp_tools_reference.md) — the 34 agent tools, with examples.
- [CLI](reference/cli.md) — every command, grouped by purpose.
- [Configuration keys](reference/configuration-keys.md) — settings and defaults.
- [AST profile fields](reference/ast-profiles.md) — YAML schema of language profiles.
- [MCP input schemas](reference/mcp-input-schemas.json) — generated tool schemas.
- [graphit-remote skill](examples/skills/graphit-remote/SKILL.md) — an example skill for a remote
  Graphit server.

## For contributors

- [Architecture](architecture/README.md) — how the pieces fit together.
- [Development](development/README.md) — build, test and release.
- [Design system](specs/design_system.md) — visual and interaction reference for the UI.
- [CONTRIBUTING.md](../CONTRIBUTING.md)
