---
title: "CLI reference"
description: "All graphit commands grouped by purpose, with their main options."
---

# CLI reference

Every command has `--help` with all its options: `graphit <command> [<subcommand>] --help`.

## Global options

| Option | Meaning |
|---|---|
| `--json` | print JSON for scripts instead of text |
| `-c, --config KEY=VALUE` | override a setting for this command (repeatable) |
| `--non-interactive` | never prompt |
| `--project-version <name>` | use another version (branch) of the current project |
| `--global-dir <dir>` | another installation directory (default `~/.graphit`, or `GRAPHIT_GLOBAL_DIR`) |
| `-V, --version` | print the version |

Code and record commands take `--project <P>`: a project ID, name, directory, or an installed
context `id@version` (default: the current checkout). Errors go to stderr, as
`{"error":{"code","message"}}` with `--json`.

## Setup

| Command | Does |
|---|---|
| `init [--agent A] [--project-dir D] [--name N] [--project-id ID] [--broker URL [--broker-provider P] [--device \| --service-credential-file F]]` | prepare the project, start the daemon, install agent A's integration in the project (once per agent; omitted: the default agent, OpenCode when none); the local provider is active unless `--broker` replaces it: it signs in to the Broker and makes it the installation's one provider (no local models) |
| `init --global [--agent A]` | install agent A's integration in your user configuration instead of a project, so every session of A in any folder gets it ([Global install](../guides/agents-integration.md#global-install)); no project is needed |
| `sync [--agent A] [--project-dir D]` | reconcile Hub artifacts, skills, helper agents, Git and agent hooks, MCP config in the project, and refresh every global install |
| `remove [--agent A] [--project-dir D]` | remove the project integration, or one agent's |
| `remove --global --agent A` | remove agent A's global install: what Graphit wrote, nothing else |
| `uninstall` | stop and remove the user installation, its global installs and its local data |
| `self-update` | install the latest release and resume the daemon |
| `config set\|get\|list\|unset [--global]` | read and write settings ([Configuration](../guides/configuration.md)) |
| `models [status]` | the selected local models and the daemon's automatic download of them (progress, last error, next retry) |
| `models install embeddinggemma2\|bge-reranker-v2-m3 [--file F]`, `models select <manifest>` | install a local model by hand (the daemon downloads them by itself while the local provider is active), or select another manifest |

Agents: every `--agent` name in [Agent integration](../guides/agents-integration.md#supported-agents).

A project integration writes only inside the project (and Graphit's own installation
directory). Only `init --global` writes an agent's user configuration (`~/.codex`,
`~/.config/opencode`, …; for Claude Code a plugin), and Kimi Code's hooks, which exist only
there; see [Agent integration](../guides/agents-integration.md#global-install).

## Agent integration

| Command | Does |
|---|---|
| `coordinator install\|remove --agent A` | main-agent instructions, MCP entry and hooks |
| `hooks install\|remove --agent A` | context hooks only |
| `roles install [--agent A] [--role scout\|tracker\|scribe]` | helper agents |
| `roles run --prompt P [--role R] [--model M]` | run a helper agent |
| `skills sync [--agent A]` | module skills |
| `mcp [--project-dir D]` | serve MCP over stdio (used by agents) |
| `mcp run <name>` | start the MCP server artifact `.graphit/mcp/<name>` (else the machine's) through uv over stdio; what agents run |
| `mcp add <name>` | write `graphit mcp run <name>` into the MCP config of the project's agents |

## Search

[One ranked search](../guides/search.md) over every module.

| Command | Does |
|---|---|
| `search <text> [--mode fts\|semantic\|hybrid] [--kind task,session,memory,answer,knowledge,ast] [--scope project\|user\|all] [--since T] [--until T] [--sort relevance\|recent\|timeline] [--period day\|week\|month] [--limit N]` | search every kind at once; `--since`/`--until` take RFC 3339, `YYYY-MM-DD` or `7d`/`2w`; prints `{hits, legs, timeline?}` |

## Code (AST)

| Command | Does |
|---|---|
| `ast search <query> [--mode fts\|semantic\|hybrid\|vector] [--limit N]` | ranked search (default `hybrid`) |
| `ast query <cypher> [--param NAME=JSON] [--param-string NAME=TEXT]` | read-only Cypher |
| `ast schema [--sample]` | labels and relationships, optionally with example rows |
| `ast neighborhood <key> --label L [--relationship R] [--direction outgoing\|incoming] [--limit N] [--cursor C]` | an entity's neighbours |
| `ast reach <key> [--label L] [--direction incoming\|outgoing] [--depth N] [--relationship R]... [--limit N]` | callers, callees or impact, nearest first |
| `ast source --path P\|--entity E [--start A] [--end B] [--pattern P]` | read source |
| `ast export --output F [--project-dir D \| --context ID@VERSION]` | package a code graph |
| `index status` | indexing state, and the embedding space with each module's `embedded` of `total` |
| `index run [--module ast\|knowledge] [--wait-ms N]` | request a rescan |

## Service mesh

The [service mesh](../guides/mesh.md) of this checkout, kept in its `.graphit/mesh.yaml` and resolved against the other installed projects.

| Command | Does |
|---|---|
| `mesh lookup [QUERY] [--node project\|resource\|external]` | registered systems a name, alias, host or id may mean, exact matches first (no query: every one) |
| `mesh file` | this checkout's `.graphit/mesh.yaml` |
| `mesh graph [--versions default\|all]` | every system and edge |
| `mesh system [SYSTEM] [--version V]` | one system's interfaces, dependencies and edges (default: this checkout) |
| `mesh consumers [SYSTEM] [--version V] [--kind K] [--identity I]` | systems that depend on it |
| `mesh providers [SYSTEM] [--version V] [--kind K] [--identity I]` | systems it depends on |
| `mesh impact --kind K [--identity I] [SYSTEM] [--version V] [--depth N]` | systems affected by changing an interface, transitively (depth 1–8, default 3) |
| `mesh drift [SYSTEM]` | dependencies their target does not list, or whose target's mesh is not here |
| `mesh outage [SYSTEM] [--depth N]` | systems down or degraded if a system, resource (`resource:postgres://orders-db`) or outside system (`external:stripe`) is unavailable (depth 1–12, default 6) |
| `mesh history [SYSTEM] [--version V] [--before N] [--limit N]` | a system's revisions, newest first, with what each one changed |
| `mesh compare [SYSTEM] [--version V] [--from N\|--at WHEN] [--to N]` | what changed between two revisions (default: the last change) |
| `mesh search <QUERY> [--system S] [--version V] [--kind K] [--limit N]` | entries of every revision, current or removed |
| `mesh save provides\|consumes <identity> --kind K [--role R] [--version V] [--target SYSTEM] [--target-name N] [--target-version V] [--evidence PATH[:LINE]]... [--note N] [--confirm-distinct ID]...` | record an interface or a dependency; a dependency other than a resource needs `--target` (project id, name or alias, or `external:<id>`), and evidence is required |
| `mesh save external <id> --name N [--alias HOST]... [--note N] [--confirm-distinct ID]...` | register an outside system |
| `mesh save alias <name> [--confirm-distinct ID]...` | a name other systems use for this one |
| `mesh save description <text>` | what this system is for |
| `mesh delete provides\|consumes\|alias\|external\|description [<identity>] [--kind K] [--target SYSTEM]` | remove an entry (an outside system only when nothing uses it) |

`graph`, `system`, `consumers`, `providers`, `drift`, `impact`, `outage` and `lookup` take `--at WHEN` (an RFC 3339 time or a date) to answer for the [past](../guides/mesh.md#history); `system`, `consumers`, `providers` and `impact` also take `--revision N`. Without either they answer for the latest.

Kinds: `http`, `grpc`, `graphql`, `topic`, `package`, `database`, `resource`. A save naming an unknown, ambiguous or similar system is refused with the candidates; see [One name per system](../guides/mesh.md#one-name-per-system).

## Knowledge

| Command | Does |
|---|---|
| `knowledge search <query> [--mode fts\|semantic\|hybrid] [--limit N] [--cursor C]` | search pages |
| `knowledge get <slug> \| --path P [--start A] [--end B]` | read a page |
| `knowledge list [--view heads\|lint\|log] [--limit N] [--cursor C]` | pages, lint findings or the change log |
| `knowledge export --output O [--format native\|markdown\|okf\|obsidian]` | export |
| `references <id> --kind task\|session\|knowledge [--direction outgoing\|incoming] [--cursor C]` | links between records and pages |

## Memory

| Command | Does |
|---|---|
| `memory search [text] [--mode M] [--classification C] [--tag T] [--mandatory[=BOOL]] [--important[=BOOL]] [--deleted] [--limit N] [--scope project\|user]` | search; without text, list |
| `memory get <id> [--history] [--scope S]` | read a record, optionally with its revisions |
| `memory save [--id ID] [--title T] [--body B \| --body-file F] [--classification C] [--tag T]… [--mandatory[=BOOL]] [--important[=BOOL]] [--scope S]` | create (no `--id`) or change; prints `{id, revision}` |
| `memory delete <id> [--scope S]` | delete (history is kept) |
| `memory index [--scope S] [--refresh]` | build or refresh the search index (and the Answers index when enabled) |

## Answers

Saved explanations ([Answers](../guides/answers.md)). `--scope user` (default) is your own;
`--scope project` is the project's shared Answers.

| Command | Does |
|---|---|
| `answer list [--limit N] [--cursor C] [--scope S]` | latest Answers first |
| `answer search <text> [--mode fts\|semantic\|hybrid] [--limit N] [--scope S]` | search; without a model, falls back to `fts` |
| `answer get <id> [--thread] [--history] [--scope S]` | read one, with its question and refinements or every revision |
| `answer save [--id ID] [--question Q] [--document D \| --document-file F \| --replace QUOTE --with TEXT] [--title T] [--revision N] [--note N] [--reference TYPE:ID:RELATION]… [--scope S]` | create (no `--id`; `--question` and a document) or change; prints `{id, scope, revision, title}` |
| `answer delete <id> [--revision N] [--scope S]` | delete (history is kept) |
| `answer share <id> [--revision N]` | move your Answer into the project |
| `answer unshare <id> [--revision N]` | move a project Answer you shared back to your own |
| `answer shares [--state all\|private\|shared] [--limit N] [--cursor C]` | your Answers with their share state, and the project's shared ones |
| `answer refine <id> <instruction> --intent correct\|clarify\|expand\|ask [--quote Q] [--revision N] [--scope S]` | ask the default agent to fix, clarify or expand the Answer (or the `--quote` passage), or to answer a question about it; waits, then prints `{turn_id, state, revision, reply}` |

`--replace` changes one passage, which must occur exactly once in the current document.
`--revision` is the revision you read (default: the current one); a stale one is refused with
`answer_changed`. `answer refine` runs the agent read-only in the current checkout and writes
nothing when its output is malformed (`invalid_output`).

## Tasks

| Command | Does |
|---|---|
| `task find [text] [--kind task\|session] [--mode M] [--status S] [--session-id ID] [--blocked] [--flagged] [--limit N] [--cursor C]` | find tasks or sessions |
| `task get <id> [--history] [--comments]` | read a task or session |
| `task save [--id ID] [--kind task\|session] [--title T] [--description D] [--strategy S] [--session-id ID] [--parent-id ID] [--depends-on ID]… [--task-type T] [--priority N] [--start-date D] [--end-date D] [--due-date D] [--acceptance A]… [--flagged[=BOOL]] [--commit SHA] [--status S] [--reference TYPE:ID:RELATION]…` | create (`--kind`, no `--id`) or change; prints `{id, status}` |
| `task note <id> <body> [--kind progress\|note\|decision\|problem\|lesson\|knowledge] [--next-step S]` | record progress (replaces it) or add a comment |
| `task export [--output F]` | every session and task as one JSON document |

Status values: `open`, `in_progress`, `completed`, `cancelled`.

## Hub

| Command | Does |
|---|---|
| `hub search [query] [--type K] [--id ID]` | installed artifacts (`query` = ID prefix) |
| `hub search --remote --provider P [query] [--producer ID] [--type K] [--id ID]` | a provider's producers (by name prefix), or one producer's catalog |
| `hub read --type K --id ID [--version V] [--path F]` | an installed manifest or file |
| `hub install\|update --provider P --producer ID --type K --id ID [--version V]` | install or update in this project |
| `hub remove --type K --id ID [--version V]` | remove from this project (refused for an artifact the Broker requires or an installed power lists); removing a power removes the members nothing else needs |
| `hub install-local --source-dir D --producer ID --kind K --id ID --version V` | install from a folder |
| `hub install-native --provider P --producer ID --kind ast\|knowledge --id ID --version V` | install an indexed context |
| `hub sync [--global]` | reinstall the recorded versions |
| `hub forget --kind K --id ID [--version V]` | drop an installation record, keep its files (refused like `remove`) |
| `hub publish --provider P --kind K --id ID --version V --name N [--dependency K ID V]… [--set-latest]` | publish a file artifact |
| `hub publish-native --provider P --kind ast\|knowledge --id ID --version V --name N [--skip-project-metadata]` | publish this project's code graph or wiki; `--skip-project-metadata` leaves the Hub project's name untouched |
| `hub unpublish --provider P --producer ID --kind K --id ID --version V \| --all-versions \| --retain N` | retract from the catalog; `--retain N` keeps the newest N versions and `latest` |
| `hub set-latest --provider P --producer ID --kind K --id ID --version V` | point `latest` at a version the catalog already holds (rollback) |
| `package install\|export\|inspect\|import` | move native packages by file |

Types: `skill`, `agent`, `rule`, `command`, `workflow`, `power` (a set of other artifacts, from a
`POWER.json`), `mcp` (a Python server run through uv, or a config-only definition; see
[MCP server artifacts](../guides/hub.md#mcp-server-artifacts)), `language`, `hook` (a Git hook named `<name>.<event>.sh` or
`<name>.<event>.md`), and `ast`, `knowledge` for indexed contexts. `sync` also installs the
artifacts the active Broker requires. A `--provider` that is not configured is refused with
`unknown_provider`, naming the configured ones. See [Hub](../guides/hub.md).

## Accounts and remote access

| Command | Does |
|---|---|
| `provider show\|add\|update\|remove --yes` | the installation's one provider (local, with S3 or model services, or a Broker); `add` replaces the configured one and names it, `remove` returns to the local provider |
| `login --provider P --profile N [--device \| --service-credential-file F]` | sign in; a service credential signs a server in for good |
| `account show` | the active sign-in |
| `logout`, `refresh` | sign out, renew a Broker session |
| `now --provider P --project-id ID` | live project activity through a Broker |

## Daemon, UI, projects, Git

| Command | Does |
|---|---|
| `daemon status\|start\|stop\|restart` | control the daemon |
| `daemon install [--login]`, `daemon login enable\|disable`, `daemon uninstall` | OS user service |
| `daemon foreground` | run in the terminal |
| `daemon --worker` | run only Broker indexing jobs, with no listener, UI or MCP ([workers](../guides/indexing-workers.md)) |
| `ui [--no-open]` | open or print the web UI URL |
| `tray` | Linux tray icon |
| `projects list [query]` | known projects, versions and checkouts |
| `projects label-set\|label-unset --project-id ID --key K [--value V]` | label projects |
| `projects maintain-checkout\|retire-checkout --project-id ID` | resume or stop work for a checkout |
| `projects forget <id\|name> --yes` | delete a project no checkout uses: its list entry and its local Memory, Task, Answers and index |
| `git install\|sync\|remove` | register Git hooks |
| `git snapshot`, `git restore [<commit>]` | retry a task/memory/shared-Answer snapshot or restore |
| `hook run <name>.<event>.md [args…]` | run a `.md` Git hook of this project (a file in `.graphit/hooks/`, by name) with the default agent, read-only; exits 0 only when the agent's `GRAPHIT_HOOK_RESULT` line says `pass` ([agent hooks](../guides/hub.md#agent-hooks-md)) |
