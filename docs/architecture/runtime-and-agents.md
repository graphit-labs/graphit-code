# Runtime, roles and hooks

This page covers how Graphit integrates with agent hosts (Claude Code, Codex, Cursor, Kiro,
OpenCode, Qwen, Kimi, Antigravity): the instructions it renders, the hooks it installs, and the
managed sub-agent roles it runs.

## Instruction templates

All instruction text lives in `templates/agent-instructions/` and is compiled into the binary
with `include_str!` by `crates/graphit-runtime`:

| Directory | Used for |
|---|---|
| `skills/` | module skills (`graphit-ast`, `-hub`, `-knowledge`, `-memory`, `-task`): entry, description and reference files (`skill_instructions.rs`) |
| `policy/hooks/` | text injected by session hooks: bootstrap (memory/task recall, planning), router, worker protocol, host-specific compensations (`policy_instructions.rs`) |
| `policy/mandates/` | per-module rules for Coordinator and Delegate audiences |
| `policy/prompts/` | Dream consolidation prompts |
| `roles/` | Scout / Tracker / Scribe role prompts and summaries (`role_instructions.rs`) |
| `coordinator/` | the Coordinator agent (`AGENT.md`, `prompt.md`) |
| `live/`, `knowledge-question.md` | Live investigation agent and Knowledge Ask instruction |
| `shared/`, `protocol.md` | shared workflow and contract fragments |

Templates are rendered with MiniJinja (`instructions.rs::render_instruction`) under template,
size, fuel and recursion limits. Overrides by name are looked up in order
**Project** (`.graphit/rules/`) > **Global** (`<global>/rules/`) > **Hub** > **Broker** >
**compiled default**; an override can include the default through the `defaults/<name>` alias.

## Bundled agent material

- `graphit sync` (`sync_entry.rs`) reconciles, for each selected host: module skills
  (`compiled_skills.rs`), the Coordinator agent (`project_coordinator_install.rs`), session hooks
  and MCP registration (`project_hook_install/`), plus installed Hub artifacts. Writes go through
  the [artifact store](core-and-filesystem.md#artifact-store), so local edits are detected.
- The MCP registration launches `graphit mcp` (see [Servers](servers-and-cli.md#stdio-proxy)).
- Host file locations come from the Hub adapters (see [Hub](hub.md#host-adapters)).

## Session hooks

Hosts call the hidden command

```sh
graphit _session-hook --engine <host> --event <event> [--recipient coordinator|role] [--project-dir ...]
```

which forwards to the `graphit_session_hook` MCP tool (`source_server/project_hook.rs`). The
daemon composes the response from project state (`project_hook_context/`): relevant Memory
(mandatory items), active Task session, project version notices and routing guidance, then
encodes it in the host's native hook format (`graphit-runtime/src/output.rs`).

Events (`HookEvent`): `SessionStart`, `UserPromptSubmit`, `SubagentStart`, `BeforeAgent`,
`PostToolUse`, `AfterTool`, `PreInvocation`, `PostInvocation`, `Stop`, `SessionEnd`,
`SystemTransform`, `SessionCompacting` — each host supports a subset. Events that
carry no context (`Stop`, `SessionEnd`) only request an asynchronous project rescan.

## Managed roles

`graphit-runtime/src/roles.rs`, `graphit-app/src/managed_roles*`, `managed_role_run/`. Roles are
narrow sub-agents a coordinating agent can delegate to:

| Role | Modules | Writes | Shell |
|---|---|---|---|
| Scout | memory, task, ast, knowledge, hub | no | no |
| Tracker | ast, knowledge, task | no | yes |
| Scribe | task, memory | yes | no |

- `graphit roles install|sync` publishes role agent definitions (`<brand>-<role>`) into host
  directories; `graphit roles run` (or `/admin/roles/run`) starts one.
- A run receives a short-lived role credential (see [Auth](auth-and-broker.md#role-credentials))
  through `GRAPHIT_ROLE_*` variables and talks to `/roles/mcp`, whose catalogue is filtered by
  the role's permissions.
- The child is either a CLI process adapter or an ACP session
  (`managed_role_run/native/{process,acp}.rs`).

## Live investigations

`/live` in the UI starts an ephemeral investigation: an agent CLI runs with the Live instruction
(`templates/agent-instructions/live/agent.md`) and `graphit mcp --live-user`, which exposes only
Live tools (`graphit_live_context`, knowledge heads/page/search, and AST tools when an AST
context is selected) scoped to the selected installed contexts. Activity and the answer stream to
the browser; sessions are kept in a journal for replay (`knowledge_live/`).
