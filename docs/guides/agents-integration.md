---
title: "Agent integration"
description: "What graphit init installs for each coding agent, how to activate it, and how to connect any MCP client."
---

# Agent integration

## What gets installed

`graphit init --agent <name>` (and later `graphit sync`) writes, in each agent's own format:

| Piece | Purpose |
|---|---|
| **MCP server** | runs `graphit mcp` so the agent can call the [Graphit tools](mcp_tools_reference.md) |
| **Instructions** | tell the main agent how to use AST, Knowledge, Memory, Task and Hub |
| **Module skills** | `graphit-ast`, `graphit-knowledge`, `graphit-memory`, `graphit-task`, `graphit-hub` |
| **Helper agents** | `graphit-scout` (recall and locate, read-only), `graphit-tracker` (impact of a change, read-only), `graphit-scribe` (write decided content into Task and Memory) |
| **Context hooks** | on session start and each prompt, deliver mandatory memory and the open task session; on stop, request a rescan |

Generated files call `graphit` through `PATH` with project-relative paths, so they can be
committed and work on other machines.

## Supported agents

| Agent | `--agent` | Where Graphit writes | One-time step |
|---|---|---|---|
| Codex | `codex` | `.codex/` (hooks in `.codex/hooks.json`), skills in `.agents/skills/` | run `/hooks` and trust the Graphit hooks; again when they change |
| Claude Code | `claude` | `.claude/`, `.mcp.json` | accept the workspace-trust prompt |
| Cursor | `cursor` | `.cursor/` (hooks, `rules/graphit-workflow.mdc`) | new Composer chat; enable the hook under **Customize → Hooks** if needed |
| Kiro | `kiro-v3` | `.kiro/` agent profile with MCP and hooks | use the profile name `init` reports; start Kiro with the V3 engine |
| OpenCode 2 | `opencode` | `opencode.json`, `.opencode/plugins/` | restart OpenCode |
| Antigravity | `antigravity` | `.agents/` (hooks in `.agents/hooks.json`) | new conversation |
| Qwen Code | `qwen` | `.qwen/settings.json` | new session |
| Kimi Code | `kimi` | global `~/.kimi-code/` config and `mcp.json` | restart Kimi Code |

- **Cursor Cloud** runs no session-start hooks or local MCP: commit the generated rule and connect
  Graphit over HTTP MCP.
- **Kimi** files are global; they stay until the last project removes its integration.
- Several agents can share a project: run `init` or `sync` once per agent.

## Keep it up to date

```bash
graphit sync                              # everything for the configured agent
graphit sync --agent claude
graphit coordinator install --agent codex # instructions, MCP entry and hooks
graphit hooks install --agent codex       # hooks only
graphit roles sync --agent codex          # helper agents
graphit skills sync --agent codex         # module skills
graphit remove --agent cursor             # withdraw one agent
```

If you edited a generated file, sync reports a conflict instead of overwriting it.

## Customize the instructions

Put Markdown overrides in `.graphit/rules/` (project) or `~/.graphit/rules/` (all projects).
Project overrides win over global ones, which win over Hub bundles and the built-in text. Run
`graphit sync` afterwards.

## Check it

In a **new** agent session, ask which Graphit tools it has, then a question that needs the code
graph or the docs, then "what were we working on?". If hooks run but tools are missing (or the
reverse), check the MCP configuration and the agent's tool permissions; they are separate. A
custom sub-agent needs the `graphit_*` tools in its allowlist.

## Any other MCP client

Local, over stdio, started from the project folder:

```json
{ "mcpServers": { "graphit": { "command": "graphit", "args": ["mcp"] } } }
```

Use `graphit mcp --project-dir <path>` if the client starts elsewhere. The daemon also serves MCP
over HTTP at `http://<mcp.host>:<mcp.port>/mcp`; remote access needs Graphit Broker sign-in (see
[Remote sharing](remote-sharing.md#http-mcp-for-remote-agents)). With a custom
`GRAPHIT_GLOBAL_DIR`, the agent process needs the same variable and `graphit` on its `PATH`.
