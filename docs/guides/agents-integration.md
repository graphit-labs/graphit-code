---
title: "Agent integration"
description: "What graphit init installs for each coding agent, the one-time steps each agent needs, and the known limits."
---

# Agent integration

## What gets installed

`graphit init --agent <name>` (and later `graphit sync`) writes, in each agent's own format:

| Piece | Purpose |
|---|---|
| **AGENTS.md block** | the coordinator mandates and module routing, between `<!-- graphit:begin -->` and `<!-- graphit:end -->` |
| **CLAUDE.md import** | Claude Code only, and only when you have a `CLAUDE.md`, `.claude/CLAUDE.md` or `CLAUDE.local.md` (Claude then ignores AGENTS.md): a managed `@AGENTS.md` line in the first of them. Without one, Claude reads AGENTS.md directly and Graphit creates no Claude file |
| **MCP server** | runs `graphit mcp --stdio` so the agent can call the [Graphit tools](mcp_tools_reference.md) |
| **Module skills** | `graphit-ast`, `graphit-knowledge`, `graphit-memory`, `graphit-task`, `graphit-hub`, in `.agents/skills/` wherever the agent reads it |
| **Helper agents** | `graphit-scout` (recall and locate, read-only), `graphit-tracker` (impact of a change, read-only), `graphit-scribe` (write decided content into Task and Memory), with Graphit's MCP tools wherever the format allows |
| **Context** | mandatory memory and the open task session, injected through the best channel the agent has (below) |

Generated files call `graphit` through `PATH` with project-relative paths, so they can be
committed and work on other machines. Hook commands name no branch or version: the hook resolves
the project version from the current checkout when it runs, so switching branches never changes
the hook files. Graphit owns only its marked block, its `graphit` keys and
hook entries, and the files it creates; the rest of each file is kept as is. If you edit a
Graphit-owned piece, `sync` reports a conflict and leaves your edit alone. Unchanged files are not
rewritten, so agents that re-approve changed hooks (Codex) ask again only when the hooks change.

Several agents can share a project: run `init` or `sync` once per agent. Shared files (AGENTS.md,
`.mcp.json`, `.agents/skills/`) hold one Graphit entry, kept until the last agent is removed.

## Context injection, best channel first

1. A native hook that returns context at session start and on each prompt.
2. A plugin lifecycle hook (OpenCode, Kilo, Amp, Pi).
3. An event the agent does support: Copilot (session and subagent start), Cursor (session start,
   then once per prompt after the first tool call), Auggie and Grok (after the first tool call of
   a session), Antigravity (session start, before and after each invocation, sent only when it
   changed, because Antigravity keeps injected steps in history).
4. The AGENTS.md block, which tells the agent to recall memory and the task session at the start
   of each task when no context arrived.
5. The MCP server's `initialize` instructions, which carry the same mandates to any MCP client
   (below).

Stop and session-end hooks request a rescan and inject nothing.

## Supported agents

| Agent | `--agent` | MCP entry | Helper agents | Context |
|---|---|---|---|---|
| Claude Code | `claude` | `.mcp.json` | `.claude/agents/`, with MCP | SessionStart, UserPromptSubmit |
| OpenAI Codex | `codex` | `.codex/config.toml` | `.codex/agents/*.toml`, no MCP (read-only by instruction) | SessionStart, UserPromptSubmit |
| GitHub Copilot (CLI and VS Code Copilot harness) | `copilot` | `.mcp.json` | `.github/agents/`, with MCP | sessionStart, subagentStart |
| Cursor (IDE and `cursor-agent`) | `cursor` | `.cursor/mcp.json` | `.cursor/agents/`, inherit MCP | sessionStart, postToolUse once per prompt |
| Google Antigravity (`agy`) | `antigravity` | `.agents/mcp_config.json` | `.agents/agents/`, with MCP | SessionStart, PreInvocation, PostInvocation |
| Kiro (IDE and CLI, V3) | `kiro-v3` | `.kiro/settings/mcp.json` and the profile | `.kiro/agents/`, with MCP | hooks in the `graphit-coordinator` profile |
| OpenCode 2 | `opencode` | `opencode.json` | `.opencode/agents/`, with MCP | plugin `.opencode/plugins/graphit.js` |
| Qwen Code | `qwen` | `.qwen/settings.json` | `.qwen/agents/`, with MCP | SessionStart, UserPromptSubmit |
| Kimi Code | `kimi` | `.kimi-code/mcp.json` | `.kimi-code/agents/`, with MCP | UserPromptSubmit (global hooks) |
| Factory Droid | `droid` | `.factory/mcp.json` | `.factory/droids/`, with MCP | SessionStart, UserPromptSubmit |
| Devin (Desktop and CLI) | `devin` | `.devin/mcp_config.json` | `.devin/agents/`, with MCP | SessionStart, UserPromptSubmit |
| Grok Build | `grok` | `.grok/config.toml` | `.grok/agents/`, with MCP | PostToolUse, once per session |
| Cline (extension and CLI) | `cline` | one-time step | `.cline/agents/`, no MCP (read-only by instruction) | TaskStart, UserPromptSubmit hook scripts |
| Kilo Code | `kilo` | `kilo.json` | `.kilo/agents/`, with MCP | plugin `.kilo/plugin/graphit.js` |
| Mistral Vibe | `vibe` | `.vibe/config.toml` | `.vibe/agents/*.toml`, no MCP (read-only by instruction) | session_start, pre_agent |
| Augment Auggie | `auggie` | `.augment/settings.json` | `.augment/agents/`, with MCP | PostToolUse, once per session |
| JetBrains Junie | `junie` | `.junie/mcp/mcp.json` | `.junie/agents/`, with MCP | AGENTS.md |
| Amp | `amp` | `.amp/settings.json` | none (plugin-only agents) | plugin `.amp/plugins/graphit.ts` |
| goose | `goose` | one-time step | `.goose/agents/`, with MCP | AGENTS.md |
| Pi | `pi` | `.pi/mcp.json` | none | extension `.pi/extensions/graphit.ts` |
| Qoder CLI | `qoder` | `.mcp.json` | `.qoder/agents/`, with MCP | SessionStart, UserPromptSubmit |
| CodeBuddy Code | `codebuddy` | `.mcp.json` | `.codebuddy/agents/`, with MCP | SessionStart, UserPromptSubmit |
| Hermes Agent | `hermes` | one-time step | none | AGENTS.md |

**Instruction-level hosts** get the AGENTS.md block, the MCP entry and the skills; they have no
hooks or no custom subagent files:

| Agent | `--agent` | MCP entry |
|---|---|---|
| Zed | `zed` | `.zed/settings.json` (`context_servers`) |
| Warp | `warp` | `.mcp.json` |
| Crush | `crush` | `.crush.json` |
| JetBrains AI Assistant / Air | `jetbrains` | one-time step |

**Not supported** (discontinued or superseded): Gemini CLI (use `antigravity`), Windsurf and
Cascade (use `devin`), Roo Code, Continue and Aider.

## One-time steps

`graphit init` prints the steps for the selected agent under `next_steps`.

- **Claude Code**: accept the workspace trust dialog and approve the `graphit` server from `.mcp.json`.
- **Codex**: trust the project (untrusted projects ignore `.codex/config.toml` and `.codex/hooks.json`), then trust the Graphit hooks in `/hooks`.
- **Copilot**: trust the folder; workspace MCP and repository hooks run only in trusted folders (`--trust-folder` for one headless run).
- **Cursor**: trust the workspace; headless runs need `--trust --approve-mcps`.
- **Antigravity**: sign in once interactively (`agy`); headless runs need cached credentials.
- **Kiro**: trust the workspace and select the `graphit-coordinator` agent (`/agent` or `chat.defaultAgent`).
- **Qwen Code**: trust the folder (`security.folderTrust`) or approve the project hooks when asked.
- **Kimi Code**: approve the project `.kimi-code/mcp.json`; `kimi -p` needs `KIMI_CODE_TRUST_WORKSPACE=1`.
- **Droid**: trust the folder when the TUI asks.
- **Devin**: trust the workspace (Restricted Mode disables hooks and agents); `devin -p` in an untrusted folder needs `--respect-workspace-trust false`.
- **Grok Build**: trust the folder with `/hooks-trust` or `--trust`.
- **Cline**: add the MCP server once with `cline mcp add graphit --yes -- graphit mcp --stdio`; in the VS Code extension, turn on Settings → Features → Enable Hooks.
- **Mistral Vibe**: trust the folder (`vibe -p --trust` for one run).
- **Auggie**: allow indexing on first run (`--allow-indexing` in automation).
- **Junie**: approve the project MCP server; headless runs need `--trust-project`.
- **Amp**: approve the workspace server once with `amp mcp approve graphit`.
- **goose**: add the extension once with `goose configure` (command `graphit mcp --stdio`).
- **Pi**: trust the project; Pi reads `.pi/mcp.json` only after project trust.
- **Hermes**: add the MCP server in Hermes' config (command `graphit`, args `mcp --stdio`).
- **Zed**: trust the worktree; Restricted Mode holds back project MCP servers and skills.
- **Warp**: approve the project MCP server; Warp asks again after every restart.
- **JetBrains AI Assistant / Air**: add the server in the IDE (Settings → Tools → AI Assistant → MCP) or `~/.jetbrains/mcp/mcp.json`.

## Agents that read each other's files

Copilot, Cursor, Devin, Droid, Grok, Qoder and CodeBuddy also run the hooks in
`.claude/settings.json`, and several agents read `.mcp.json`. Graphit's hook command detects the
agent that actually runs it (from the hook payload and the process that started it), answers in
that agent's format, and injects the context once per agent session: when a Claude-format hook and
the agent's own hook both fire, the second one prints nothing. An agent that cannot use an event
(Copilot drops per-prompt output; Grok drops session-start output) gets nothing from it.

MCP entries share one name, `graphit`, so an agent that reads two files (Grok reads
`.grok/config.toml` and `.mcp.json`; Warp, Copilot, Qoder and CodeBuddy share `.mcp.json` with
Claude Code) resolves one server. What remains:

- **Zed** reads only the first instruction file it finds: a `.rules`, `.cursorrules`,
  `.windsurfrules`, `.clinerules` or `.github/copilot-instructions.md` file hides AGENTS.md.
- **Junie** reads `.junie/AGENTS.md` instead of the root file when it exists.
- **Crush** reads CLAUDE.md and AGENTS.md together; when your CLAUDE.md carries the import, it
  sees the mandates twice.

## Known limits

- **Kimi Code** hooks are global (`$KIMI_CODE_HOME/config.toml`); they stay while any project uses them.
- **Kiro** hooks run in the Graphit coordinator profile; the default agent gets AGENTS.md only.
- **Cline**: the CLI runs start and prompt hooks asynchronously, so their context may arrive late;
  hook scripts are POSIX shell scripts.
- **Copilot, Cursor, Auggie, Grok**: no per-prompt context from hooks (see the channels above).
- **Codex** drops AGENTS.md files over 32 KiB in total and reloads nothing mid-session.
- **OpenCode** needs version 2; OpenCode 1 reads the same files in another shape.
- **Qoder** and **CodeBuddy** follow Claude Code's layout; their docs do not list every path.
- Helper agents for **Codex**, **Cline** and **Vibe** cannot call MCP tools; their role text says
  so and keeps them read-only by instruction.

## Keep it up to date

```bash
graphit sync                              # everything for the configured agent
graphit sync --agent claude
graphit hooks install --agent codex       # AGENTS.md block, MCP entry, hooks and helper agents
graphit roles sync --agent codex          # Hub helper agents
graphit skills sync --agent codex         # module skills
graphit remove --agent cursor             # withdraw one agent
```

## Customize the instructions

Put Markdown overrides in `.graphit/rules/` (project) or `~/.graphit/rules/` (all projects).
Project overrides win over global ones, which win over Hub bundles and the built-in text. Run
`graphit sync` afterwards.

## Check it

In a **new** agent session, ask which Graphit tools it has, then a question that needs the code
graph or the docs, then "what were we working on?". If hooks run but tools are missing (or the
reverse), check the MCP configuration and the agent's tool permissions; they are separate.

## Any MCP client, local or web

Graphit works through MCP alone. Every client gets the same mandates and module routing in the
server's `initialize` instructions, including the first step of each session: check the selected
project, recall project memory and find the open task session with the Graphit tools. Hooks,
skills and instruction files only add to that; nothing depends on them.

**Local**, over stdio, started from the project folder:

```json
{ "mcpServers": { "graphit": { "command": "graphit", "args": ["mcp", "--stdio"] } } }
```

Use `graphit mcp --stdio --project-dir <path>` if the client starts elsewhere. With a custom
`GRAPHIT_GLOBAL_DIR`, the agent process needs the same variable and `graphit` on its `PATH`.

**Web agents** (Claude web custom connectors, ChatGPT connectors in developer mode, and other
remote MCP clients) connect to the daemon's HTTP MCP endpoint, `https://<host>/mcp`, served over
streamable HTTP behind HTTPS and signed in through a Graphit Broker (see
[Remote sharing](remote-sharing.md#http-mcp-for-remote-agents)):

1. Register the public MCP URL on the Broker provider (`graphit provider add … --mcp-resource
   https://<host>/mcp`) and enable dynamic client registration on the Broker.
2. In Claude web, add a custom connector with that URL; in ChatGPT, enable developer mode and
   create a connector with that URL and OAuth.
3. Sign in when the client opens the Broker page. Each request then runs with that user's
   permissions.

What web agents get: the instructions above (ChatGPT reads the first 512 characters as the
summary; Graphit's first paragraph stands alone) and the tools, run with the same rights as the
signed-in user has in the web UI: the Broker decides each project and module per call, so a user
reads and writes only the projects the Broker grants. Every module is there: Task
(`task_find`, `task_get`, `task_save`, `task_note`), Memory (project or USER scope), Knowledge
(`knowledge_search`, `knowledge_get`, `knowledge_list` with heads or lint), AST (`ast_search`,
`ast_source`, `ast_query`, `ast_schema`, `ast_neighborhood` with impact), Hub reads (`hub_search`, `hub_read`),
`references`, `module_skill` and `projects`. Three tools stay local and are not listed for web
agents: `git` (reads the server's checkout), `hub_install` (changes the server's project files;
an administrator installs from the web UI) and `knowledge_ask` (starts an agent on the server;
a web agent searches and reads Knowledge and answers itself).
What they cannot get: hooks (no per-session context injection), skill files, helper subagents and
project instruction files. They also cannot reach a daemon on `localhost`; the endpoint must be
public.
