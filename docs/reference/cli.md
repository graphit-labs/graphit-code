---
title: "CLI reference"
description: "All graphit commands grouped by purpose, with global options."
---

# CLI reference

Every command has `--help` with its full options: `graphit <command> [<subcommand>] --help`.

## Global options

| Option | Meaning |
|---|---|
| `--json` | structured JSON output for scripts |
| `-c, --config KEY=VALUE` | override a setting for this command (repeatable) |
| `--non-interactive` | never prompt |
| `--project-version <name>` | select another retained version of the current project |
| `--global-dir <dir>` | use another installation directory (default `~/.graphit`, or `GRAPHIT_GLOBAL_DIR`) |
| `-V, --version` | print the version |

Most project commands also take `--project-dir <dir>` (default: the current project) or
`--project-id <id>`.

## Setup

| Command | Does |
|---|---|
| `init [--agent A] [--project-dir D] [--name N] [--project-id ID]` | prepare the installation and the project, start the daemon, install the agent integration |
| `sync [--agent A] [--global]` | reconcile Hub artifacts, skills, helper agents, Git and agent hooks, MCP config |
| `remove [--agent A]` | remove the project integration (or one agent's) |
| `uninstall` | stop and remove the user installation and its local data |
| `self-update` | install the latest release and resume the daemon |
| `config set\|get\|list\|unset [--global]` | read and write settings ([Configuration](../guides/configuration.md)) |
| `models install <embeddinggemma2\|bge-reranker-v2-m3> [--file F]` | install a local model |
| `models select <manifest>` | select an installed model |

Agent names: `codex`, `claude`, `cursor`, `kiro-v3`, `opencode`, `antigravity`, `qwen`, `kimi`.

## Agent integration

| Command | Does |
|---|---|
| `coordinator install --agent A` (alias `sync`) / `coordinator remove` | main-agent instructions, MCP entry and hooks |
| `hooks install --agent A` (alias `sync`) / `hooks remove` | context hooks only |
| `roles install\|sync [--agent A] [--role scout\|tracker\|scribe]` | helper agents |
| `roles run --prompt P [--role R]` | run a helper agent |
| `skills sync [--agent A]` | module skills |
| `mcp [--project-dir D]` | serve MCP over stdio (used by agents) |

Record and code commands call the agent tools and print JSON with `--json`. `--project P`
selects a project id, name, directory or installed context `id@version` (default: the
current checkout at its current branch). Errors go to stderr: `{"error":{"code","message"}}`
with `--json`, one line otherwise.

## Code (AST)

| Command | Does |
|---|---|
| `ast search <query> [--mode fts\|semantic\|hybrid\|vector] [--limit N]` | ranked search |
| `ast query <cypher> [--param N=JSON] [--param-string N=TEXT]` | read-only Cypher |
| `ast schema [--sample]` | graph labels and relationships, with example rows |
| `ast neighborhood <key> --label L [--relationship R] [--direction incoming\|outgoing]` | a node's neighbours |
| `ast source --path P\|--entity E [--start A --end B] [--pattern P]` | read source |
| `ast export --output F [--context …]` | package a code graph |
| `index status` / `index run [--wait-ms N] [--module ast\|knowledge]` | indexing state / request a rescan |

## Knowledge

| Command | Does |
|---|---|
| `knowledge search <query> [--mode fts\|semantic\|hybrid] [--limit N]` | search pages |
| `knowledge get <slug>\|--path P [--start A --end B]` | read a page |
| `knowledge list [--view heads\|lint\|log]` | list pages, lint findings or the change log |
| `knowledge ask <question> --model M [--slug S…]` | answer with the configured model |
| `knowledge export --output O [--format native\|markdown\|okf\|obsidian]` | export |
| `references <id> --kind task\|session\|knowledge [--direction incoming]` | links between records and pages |

## Memory

| Command | Does |
|---|---|
| `memory search [text] [--scope project\|user] [--classification C] [--tag T] [--mandatory] [--important]` | search; `memory list` without text |
| `memory get <id> [--history]` | read a record (and its revisions) |
| `memory save [--id ID] [--title T] [--body B\|--body-file F] [--tag T…] [--mandatory[=BOOL]] [--important[=BOOL]]` | create or change |
| `memory delete <id>` | delete (history is kept) |
| `memory index [--scope …] [--refresh]` | build or refresh search indexes |

## Tasks

| Command | Does |
|---|---|
| `task find [text] [--kind task\|session] [--status S] [--session-id ID] [--blocked] [--flagged]` | find tasks and sessions |
| `task get <id> [--history] [--comments]` | read one task or session |
| `task save [--id ID] --kind task\|session --title T …` | create (no `--id`) or change; `--status open\|in_progress\|completed\|cancelled` |
| `task note <id> <body> [--kind progress\|note\|decision\|problem\|lesson\|knowledge] [--next-step S]` | record progress or a note |
| `task export [--output F]` | every session and task as one JSON document |

## Hub

| Command | Does |
|---|---|
| `hub search [query] [--remote --provider P [--producer ID]] [--type K] [--id ID]` | installed artifacts, or a provider's catalog |
| `hub read --type K --id ID [--version V] [--path F]` | an installed manifest or file |
| `hub install\|update\|remove --type K --id ID [--version V] [--producer ID] [--provider P]` | manage project installations |
| `hub install-local --source-dir D --producer ID --kind K --id ID --version V` | install from a folder |
| `hub install-native --provider P --producer ID --kind ast\|knowledge --id ID --version V` | install an indexed context |
| `hub sync`, `hub forget` | reapply or forget installations |
| `hub publish …`, `hub publish-native --kind ast\|knowledge …`, `hub unpublish …` | publish and retract |
| `package install\|export\|inspect\|import` | move native packages by file |

Kinds: `skill`, `agent`, `rule`, `command`, `workflow`, `power`, `mcp`, `language` (and `ast`,
`knowledge` for native contexts).

## Accounts and remote access

| Command | Does |
|---|---|
| `provider list\|show\|add\|update\|remove` | providers (local, S3, Broker, model services) |
| `login --provider P --profile N [--device]` | sign in and activate a profile |
| `account list\|show\|use` | profiles |
| `logout --profile N` / `refresh` | sign out / renew a Broker session |
| `now --provider P --project-id ID` | live project activity via a Broker |

## Daemon, UI, projects, Git

| Command | Does |
|---|---|
| `daemon status\|start\|stop\|restart` | control the daemon |
| `daemon install [--login]`, `daemon login enable\|disable`, `daemon uninstall` | OS user service |
| `daemon foreground` | run in the terminal |
| `ui [--no-open]` | open or print the web UI URL |
| `tray` | Linux tray icon |
| `projects list [query]`, `projects label-set\|label-unset\|maintain-checkout\|retire-checkout` | local project inventory |
| `git install\|sync\|remove` | register Git hooks |
| `git snapshot` / `git restore [<commit>]` | retry task/memory snapshot or restore |
