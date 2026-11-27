---
title: "Graphit Code documentation"
description: "Index of the user guides and references."
---

# Graphit Code documentation

New here? Start with [Getting started](guides/getting-started.md).

## Guides

| Guide | Read it when you want to… |
|---|---|
| [Getting started](guides/getting-started.md) | install Graphit, initialize a project and check that it works |
| [Configuration](guides/configuration.md) | change settings, turn modules on or off, exclude files |
| [Agent integration](guides/agents-integration.md) | connect Codex, Claude Code, Cursor, Kiro, OpenCode or another MCP client |
| [Code investigation](guides/code-investigation.md) | search code, query the call graph and read source |
| [Languages and parsers](guides/languages-and-parsers.md) | see supported languages, pick grammars, add a custom indexer |
| [Knowledge](guides/knowledge.md) | turn your docs into a searchable wiki and ask questions about it |
| [Memory](guides/memory.md) | keep decisions and corrections across sessions |
| [Tasks](guides/tasks.md) | track agent work in sessions and tasks |
| [Hub](guides/hub.md) | share skills, agents, rules, MCP servers and indexed contexts |
| [AI models](guides/ai-models.md) | enable semantic search, reranking, remote embedding APIs, Knowledge Ask |
| [Daemon and web UI](guides/daemon-and-ui.md) | run the background service, open the Observatory, use the tray |
| [Remote sharing](guides/remote-sharing.md) | use S3 storage, Graphit Broker sign-in, HTTP MCP or a container server |
| [Git hooks](guides/git-hooks.md) | run project checks on Git events and version tasks/memory with commits |
| [Troubleshooting](guides/troubleshooting.md) | fix common problems |

## Reference

- [CLI](reference/cli.md) — every command, grouped by purpose.
- [Configuration keys](reference/configuration-keys.md) — settings and defaults.
- [AST profile fields](reference/ast-profiles.md) — YAML schema for language profiles.
- [MCP tools](guides/mcp_tools_reference.md) — the tool families agents see.
- [MCP input schemas](reference/mcp-input-schemas.json) — generated tool schemas.

## Examples

- [graphit-remote skill](examples/skills/graphit-remote/SKILL.md) — an agent skill for reading a
  remote Graphit server over MCP.

## For contributors

Architecture and internal design live in [architecture](architecture/README.md); build, test and
release workflows live in [development](development/README.md). See also
[CONTRIBUTING.md](../CONTRIBUTING.md).
