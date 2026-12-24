---
title: "Agent integration"
description: "What graphit init installs for each coding agent, the one-time steps each agent needs, and the known limits."
---

# Agent integration

## What gets installed

`graphit init --agent <name>` (and later `graphit sync`) writes, in each agent's own format and
inside the project only:

| Piece | Purpose |
|---|---|
| **AGENTS.md block** | the coordinator mandates and module routing, between `<!-- graphit:begin -->` and `<!-- graphit:end -->` |
| **CLAUDE.md import** | Claude Code only, and only when you have a `CLAUDE.md`, `.claude/CLAUDE.md` or `CLAUDE.local.md` (Claude then ignores AGENTS.md): a managed `@AGENTS.md` line in the first of them. Without one, Claude reads AGENTS.md directly and Graphit creates no Claude file |
| **MCP server** | runs `graphit mcp --stdio` so the agent can call the [Graphit tools](mcp_tools_reference.md) |
| **Module skills** | `graphit-ast`, `graphit-knowledge`, `graphit-memory`, `graphit-task`, `graphit-hub`, in `.agents/skills/` wherever the agent reads it |
| **Helper agents** | `graphit-scout` (recall and locate, read-only), `graphit-tracker` (impact of a change, read-only), `graphit-scribe` (write decided content into Task and Memory), with Graphit's MCP tools wherever the format allows |
| **Context** | the module mandates and the mandatory PROJECT and USER memories, injected through the best channel the agent has (below); the agent recovers the open task session with the Task tools, as the mandates direct |

Generated files call `graphit` through `PATH` with project-relative paths, so they can be
committed and work on other machines. Hook commands name no branch or version: the hook resolves
the project version from the current checkout when it runs, so switching branches never changes
the hook files. Graphit owns only its marked block, its `graphit` keys and
hook entries, and the files it creates; the rest of each file is kept as is. If you edit a
Graphit-owned piece, `sync` reports a conflict and leaves your edit alone. Unchanged files are not
rewritten, so agents that re-approve changed hooks (Codex) ask again only when the hooks change.

A project integration sends nothing to an agent's home configuration (`~/.claude`,
`~/.codex`, …): every piece above lives in the project, so each project carries its own
integration. The exceptions are Kimi Code's hooks, which exist only in its global configuration
(see [Known limits](#known-limits)), and a [global install](#global-install), which you ask for.
The coordinator text is built into `graphit`; no separate copy ships beside it.

Several agents can share a project: run `init` or `sync` once per agent, on one machine or on
several with different agents. Shared files (AGENTS.md, `.mcp.json`, `.agents/skills/`) hold one
Graphit entry, kept until the last agent is removed.

The integration is per project and per agent. Separately, each machine has one **default agent**
(the global `agent`), which Graphit itself runs headless for work no agent session drives:
[Live search, Dream and role runs](#headless-runs-live-search-dream-and-role-runs). It is
also what `init` and `sync` use when `--agent` is omitted.

## Global install

`graphit init --global --agent <name>` installs the agent's integration in your user
configuration instead of a project, so every session of that agent, in any folder, gets the
mandates, the MCP server, the context hooks or plugin, the helper agents and the module skills.
No project is needed, and the agent becomes your default agent when none is set.

- In a folder that is a Graphit project, the hooks inject that project's context, as a project
  integration would. Elsewhere they inject the coordinator mandates once per session and the
  tools answer with `project` or the projects `graphit_projects` lists.
- A project integration of the same agent still works beside it: in that project the context is
  injected once per session between the two, a session that moves to another project gets that
  project's context, and the agents that let a project MCP entry override a user one use the
  project's.
- The skills are light: each one names the module and points at `graphit_module_skill`, which
  renders the full guide for the session's project.
- `graphit sync`, `graphit init` and every daemon start (so every `self-update`) refresh what a
  global install carries. Graphit owns only its blocks, keys, entries and files: your own
  settings in a shared file are kept, and a piece you edited is reported and left alone.
- `graphit remove --global --agent <name>` removes it; `graphit uninstall` removes every global
  install.

| Agent | Where | Notes |
|---|---|---|
| Claude Code | a plugin in Graphit's local marketplace (`~/.graphit/agents/claude`), installed with `claude plugin install graphit@graphit --scope user` | Claude loads it in place, so a refresh only rewrites files. A plugin carries no CLAUDE.md: the session-start hook and the MCP server instructions carry the mandates |
| OpenAI Codex | `$CODEX_HOME` (`~/.codex`): `AGENTS.md`, `config.toml`, `hooks.json`, `agents/`; skills in `~/.agents/skills` | trust the Graphit hooks once in `/hooks` |
| GitHub Copilot | `$COPILOT_HOME` (`~/.copilot`): `copilot-instructions.md`, `mcp-config.json`, `hooks/graphit.json`, `agents/`, `skills/` | |
| Cursor | `~/.cursor`: `mcp.json`, `hooks.json`, `agents/`, `skills/` | user rules live in Cursor's settings only; the hooks carry the mandates |
| Antigravity | `~/.gemini/AGENTS.md` and `~/.gemini/config/` (`mcp_config.json`, `hooks.json`, `agents/`, `skills/`) | |
| Kiro | `$KIRO_HOME` (`~/.kiro`): `steering/AGENTS.md`, `settings/mcp.json`, `skills/` | Kiro runs Graphit's hooks only in a project's `graphit-coordinator` agent |
| OpenCode | `~/.config/opencode`: `AGENTS.md`, `opencode.json`, `plugins/graphit.js`, `agents/`, `skills/` | |
| Qwen Code | `$QWEN_HOME` (`~/.qwen`): `QWEN.md`, `settings.json`, `agents/`, `skills/` | |
| Kimi Code | `$KIMI_CODE_HOME` (`~/.kimi-code`): `AGENTS.md`, `mcp.json`, `config.toml` hooks, `skills/` | |
| Factory Droid | `~/.factory`: `AGENTS.md`, `mcp.json`, `settings.json`, `droids/`, `skills/` | |
| Devin | `~/.config/devin`: `AGENTS.md`, `mcp_config.json`, `agents/`, `skills/` | no documented global hooks file: AGENTS.md carries the mandates |
| Grok Build | `$GROK_HOME` (`~/.grok`): `config.toml`, `hooks/graphit.json`, `agents/`, `skills/` | |
| Cline | `~/.cline`: `rules/graphit.md`, `data/settings/cline_mcp_settings.json`, `hooks/`, `agents/`, `skills/` | the MCP server needs no one-time step here |
| Kilo Code | `~/.config/kilo`: `kilo.json`, `plugin/graphit.js`, `agents/`; skills in `~/.kilo/skills` | its plugin carries the mandates |
| Mistral Vibe | `$VIBE_HOME` (`~/.vibe`): `AGENTS.md`, `config.toml`, `hooks.toml`, `agents/`, `skills/` | |
| Augment Auggie | `~/.augment`: `rules/graphit.md`, `settings.json`, `agents/`, `skills/` | |
| JetBrains Junie | `$JUNIE_HOME` (`~/.junie`): `AGENTS.md`, `mcp/mcp.json`, `agents/`, `skills/` | |
| Amp | `~/.config/amp`: `AGENTS.md`, `settings.json`, `plugins/graphit.ts`, `skills/` | |
| goose | `~/.config/goose/AGENTS.md`, the `~/.agents/plugins/graphit` hooks and `~/.agents/skills` | add the MCP extension once with `goose configure` |
| Pi | `$PI_CODING_AGENT_DIR` (`~/.pi/agent`): `AGENTS.md`, `mcp.json`, `extensions/graphit.ts`, `skills/` | |
| Qoder | `$QODER_CONFIG_DIR` (`~/.qoder`): `AGENTS.md`, `settings.json`, `agents/`, `skills/` | |
| CodeBuddy | `~/.codebuddy`: `CODEBUDDY.md`, `.mcp.json`, `settings.json`, `agents/`, `skills/` | review the Graphit hooks once in `/hooks` |
| Zed | `~/.config/zed`: `AGENTS.md`, `settings.json`; skills in `~/.agents/skills` | |
| Warp | `~/.agents/AGENTS.md`, `~/.warp/.mcp.json`, `~/.agents/skills` | the Warp CLI reads only its own MCP file |
| Crush | `~/.config/crush`: `CRUSH.md`, `crush.json`, `skills/` | |
| JetBrains AI Assistant / Air | `~/.jetbrains/mcp/mcp.json` | AI Assistant still needs the server added in its settings |

`XDG_CONFIG_HOME` moves the `~/.config` directories. Hermes Agent documents no global
instruction file and keeps MCP servers in YAML, so it has no global install.

## Context injection, best channel first

1. A native hook that returns the full context at session start and a short reminder on each
   later prompt (the rules stay in the session, and the MCP server instructions carry them too).
   Agents that fire the session-start hook again after a compaction, clear or resume get the full
   context again then.
2. A plugin lifecycle hook (OpenCode, Kilo, Amp, Pi).
3. An event the agent does support: Copilot (session and subagent start), Cursor (session start,
   then a short reminder once per prompt after the first tool call), Auggie and Grok (after the first tool call of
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
| OpenAI Codex | `codex` | `.codex/config.toml` | `.codex/agents/*.toml`, with the session's MCP (read-only by instruction) | SessionStart, UserPromptSubmit |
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
- Helper agents for **Cline** and **Vibe** cannot call MCP tools; their role text says so and
  keeps them read-only by instruction.
- Helper agents for **Cursor** always have a shell: Cursor cannot declare an agent without one.
  The scout and the tracker run in Cursor's read-only mode, which still allows commands that
  change nothing; the scout and the scribe are told in their role text to run no shell commands.
- Helper agents for **Codex** inherit the session's MCP servers and call Graphit's tools, but a
  Codex agent file cannot restrict tools or set its own sandbox: the scout has no shell and the
  tracker stays read-only by instruction.

## Keep it up to date

```bash
graphit sync                              # everything for the configured agent
graphit sync --agent claude
graphit hooks install --agent codex       # AGENTS.md block, MCP entry, hooks and helper agents
graphit roles install --agent codex       # Hub helper agents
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

## Headless runs: Live search, Dream and role runs

Live search, Dream, [Answer refinement](answers.md#refining-an-answer) and helper role runs start your **default agent** (the global
`agent`, which the first `graphit init --agent` sets; OpenCode when none is configured; `ai.cli` may
name another executable for it) in its headless mode, locally and with a Broker account alike. The
daemon itself needs no agent configured. Nothing switches to another agent: when the default agent
has no headless mode, or is not installed on the daemon's `PATH`, the UI and the CLI say so and
name the agents that can.

One driver speaks the **Agent Client Protocol (ACP)** to every agent that has it: sessions,
streaming, tool calls, permission answers, and the model and mode options. Native JSON drivers
remain only where there is no ACP or the native mode is better: Claude Code (`-p` stream-json, the
same format Amp emits), Codex (`codex exec --json`) and Pi (`--mode json`).

| Agent | Driver and command | Trust / permissions | Models |
|---|---|---|---|
| Claude Code | `claude -p --output-format stream-json --verbose` | read-only: `--permission-mode dontAsk`, built-ins `Read,Grep,Glob` and the Graphit read tools; role runs: `acceptEdits` | `sonnet`, `opus`, `haiku` (no listing command) |
| Codex | `codex exec --json --skip-git-repo-check` | `--sandbox read-only` (role runs: `workspace-write`) | `codex debug models` |
| Amp | `amp -x --stream-json` | runs tools without approval; read-only by instruction | its own default |
| Pi | `pi --approve -p --mode json` | read-only: `--exclude-tools bash,edit,write` | `pi --list-models` |
| Copilot | `copilot --acp` | ACP permission answers | ACP model option |
| Cursor | `agent acp` (or `cursor-agent acp`) | ACP permission answers | ACP model option |
| Antigravity | `agy acp` | ACP permission answers | ACP model option |
| Kiro | `kiro-cli acp --agent-engine=v3` | ACP permission answers | ACP model option |
| OpenCode, Kilo | `opencode acp`, `kilo acp` | ACP permission answers | `opencode models`, `kilo models` |
| Qwen, Cline, Auggie, Qoder, CodeBuddy | `qwen --acp`, `cline --acp`, `auggie --acp`, `qodercli --acp`, `codebuddy --acp` | ACP permission answers | ACP model option |
| Kimi | `kimi acp` | `KIMI_CODE_TRUST_WORKSPACE=1` | ACP model option |
| Droid | `droid exec --output-format acp` | read-only unless `--auto` | ACP model option |
| Devin | `devin --respect-workspace-trust false acp` | trust option first | ACP model option |
| Grok, Vibe, Junie, goose, Hermes | `grok agent stdio`, `vibe-acp`, `junie --acp true`, `goose acp`, `hermes acp` | ACP permission answers | ACP model option |

Zed, Warp, Crush and JetBrains AI Assistant have no headless mode Graphit can drive.

What every headless run gets:
- **Read-only** for Live search and Dream. ACP runs pick the agent's `ask` mode when it offers
  one, and Graphit answers each permission request: reads, searches and the run's Graphit tools are
  allowed, edits and commands are refused.
- **Graphit's MCP server, passed explicitly**: in the ACP `session/new` (and `session/load`), with
  `--mcp-config` for Claude Code and Amp, and `-c mcp_servers.graphit…` for Codex. Pi reads
  `.pi/mcp.json` in an approved project.
- **Models from the agent itself**: the ACP model option, the agent's listing command, or the short
  list above. *Agent default* leaves the choice to the agent.
- **The person's own AI key** on a shared server, when they saved one: it replaces the server's
  credentials for their runs ([each person's AI key](remote-sharing.md#each-persons-ai-key)).
- **Follow-ups** continue the agent's own session (`session/load`, `--resume`, `exec resume`,
  `threads continue`, `--session`).

Graphit does not pin agent versions; ACP agents must speak protocol version 1.

## Feature prompts for connected agents

An agent already connected over MCP can do the same jobs itself, with no CLI started. The server
offers three MCP prompts, rendered from the same job texts the headless runs use
(`templates/agent-instructions/features/`):

| Prompt | Arguments | What the agent does |
|---|---|---|
| `live-search` | `question`, `projects` | combines code, docs, memories and tasks of one or more projects and cites each source as a `graphit:` link |
| `dream` | `project` (required) | reads the project's memories and sends folds and deletions to `graphit_dream_apply`, which validates every revision and applies the proposal |
| `answer-refine` | `answer`, `instruction` (required), `intent` (`correct`, `clarify`, `expand`, `ask`), `scope` (`user`, `project`), `quote` | reads the Answer with `graphit_answer_get`, checks it against the code and docs, and saves the changed passage or document with `graphit_answer_save` |

Clients without prompt support get a summary of the three jobs in the server instructions.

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
`ast_source`, `ast_query`, `ast_schema`, `ast_neighborhood`, `ast_reach` for callers, callees and impact), Hub reads (`hub_search`, `hub_read`),
`references`, `module_skill` and `projects`. Two tools stay local and are not listed for web
agents: `git` (reads the server's checkout) and `hub_install` (changes the server's project
files; an administrator installs from the web UI).
What they cannot get: hooks (no per-session context injection), skill files, helper subagents and
project instruction files. They also cannot reach a daemon on `localhost`; the endpoint must be
public.
