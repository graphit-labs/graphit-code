---
title: "Agent integration"
description: "What graphit init installs for each coding agent, how to activate hooks, and how to connect any MCP client."
---

# Agent integration

## What gets installed

`graphit init --agent <name>` (and later `graphit sync`) writes, in each agent's native format:

| Piece | Purpose |
|---|---|
| **MCP server** | runs `graphit mcp` so the agent can call Graphit tools |
| **Coordinator instructions** | tells the main agent how to use AST, Knowledge, Memory, Task and Hub |
| **Module skills** | `graphit-ast`, `graphit-knowledge`, `graphit-memory`, `graphit-task`, `graphit-hub` |
| **Helper agents** | `graphit-scout` (recall and locate), `graphit-tracker` (impact of a change), `graphit-scribe` (record decided content into Task and Memory) |
| **Context hooks** | on session start and each prompt, inject mandatory memory and the open task session; on stop, request a rescan |

Generated files call `graphit` through `PATH` with project-relative paths, so they can be committed
and work on other machines.

## Supported agents

| Agent | `--agent` | Where Graphit writes | One-time step |
|---|---|---|---|
| Codex | `codex` | `.codex/` (hooks in `.codex/hooks.json`), skills in `.agents/skills/` | In Codex CLI run `/hooks` and trust the four Graphit hooks; re-trust when they change |
| Claude Code | `claude` | `.claude/` (hooks in `.claude/settings.json`) | Accept the workspace-trust prompt; check with `/hooks` |
| Cursor | `cursor` | `.cursor/` (hooks and `rules/graphit-workflow.mdc`) | Start a new Composer chat; enable the hook under **Customize → Hooks** if disabled |
| Kiro | `kiro-v3` | Kiro agent profile with MCP and hooks | Use the profile name `init` reports; start Kiro with the V3 engine |
| OpenCode 2 | `opencode` | `opencode.json`, `.opencode/plugins/` | Restart OpenCode completely |
| Antigravity | `antigravity` | `.agents/` (hooks in `.agents/hooks.json`) | Start a new conversation |
| Qwen Code | `qwen` | `.qwen/settings.json` | Start a new session |
| Kimi Code | `kimi` | global `~/.kimi-code/config.toml` and `mcp.json` | Restart Kimi Code |

Notes:

- **Cursor Cloud** does not run session-start hooks or local MCP. Commit the generated rule and
  connect Graphit over HTTP MCP at the team level.
- **Kimi** uses global files shared by all your projects; they stay until the last project
  removes its integration.
- You can install several agents in the same project: run `init` or `sync` once per agent.

## Keep it up to date

```bash
graphit sync                       # everything for the configured agent
graphit sync --agent claude
graphit coordinator install --agent codex   # instructions + MCP + hooks only
graphit hooks install --agent codex         # hooks only
graphit roles sync --agent codex            # helper agents
graphit skills sync --agent codex           # module skills
graphit remove --agent cursor               # withdraw one agent
```

If you edited a generated file, sync reports a conflict instead of overwriting it.

## Customize the instructions

Place Markdown overrides in `.graphit/rules/` (project) or `~/.graphit/rules/` (all projects).
Project overrides win over global ones, which win over Hub bundles and the built-in defaults.
Run `graphit sync` afterwards.

## Verify

In a **new** agent session:

1. Ask which Graphit workflow and tools it received.
2. Ask a question that needs the code graph or the docs; it should search with Graphit and read
   source through it.
3. Ask what was being worked on; it should find the open task session.

If the hooks run but tools are missing (or the reverse), check the MCP configuration and the
agent's tool permissions — they are separate. A custom sub-agent needs the `graphit_*` tools in its
allowlist.

## Any other MCP client

Local (stdio), started from the project folder:

```json
{
  "mcpServers": {
    "graphit": { "command": "graphit", "args": ["mcp"] }
  }
}
```

Use `graphit mcp --project-dir <path>` if the client starts elsewhere. Over HTTP, the daemon serves
MCP at `http://<mcp.host>:<mcp.port>/mcp`; remote access requires Graphit Broker sign-in — see
[Remote sharing](remote-sharing.md#http-mcp-for-remote-agents).

If you installed Graphit with a custom `GRAPHIT_GLOBAL_DIR`, the agent process must have the same
variable and a `PATH` that contains `graphit`.

The tool families are described in the [MCP tools reference](mcp_tools_reference.md).
