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

## Code (AST)

| Command | Does |
|---|---|
| `ast search <query> [--mode fts\|semantic\|hybrid\|vector] [--top-k N] [--rerank[=BOOL]] [--context ID@VER]` | ranked search |
| `ast query <cypher> [--param N=JSON] [--param-string N=TEXT] [--context …]` | read-only Cypher |
| `ast schema` / `ast sample` | graph labels and relationships / a small sample |
| `ast neighborhood --anchor-label L --anchor-key K [--direction incoming\|outgoing] [--relationship R]` | page through a node's relationships |
| `ast source <path> [--head N\|--tail N\|--start A --end B\|--pattern P] [--line-numbers] [--entity E]` | read source |
| `ast imports` | installed code contexts |
| `ast export --output F [--context …]` | package a code graph |
| `index status` / `index run` | indexing state / request a rescan |

## Knowledge

| Command | Does |
|---|---|
| `knowledge search <query> [--mode fts\|semantic\|hybrid] [--top-k N] [--artifact-id ID --artifact-version V]` | search pages |
| `knowledge source <slug> [--head N\|--start A --end B\|--pattern P]` | read a page |
| `knowledge list [--kind K] [--source-prefix P] [--stale] [--metadata-errors]` | list pages |
| `knowledge lint [--max-age-days N]` | check the whole wiki (exit 1 on issues, 3 if empty) |
| `knowledge log` | page update history |
| `knowledge ask --query Q --model M [--slug S…\|--retrieval fts\|semantic\|hybrid --top-k N]` | answer with the agent CLI |
| `knowledge export --output O [--format native\|markdown\|okf\|obsidian]` | export |
| `references knowledge\|task\|task-backlinks` | links between pages, tasks and memory |

## Memory

| Command | Does |
|---|---|
| `memory search <query> [--scope project\|user] [--mode …] [--classification C] [--tag T]` | search |
| `memory list [--scope …] [--mandatory] [--important]` | list |
| `memory get --id ID` / `memory history --id ID` | read a record / its revisions |
| `memory create\|update\|delete` | change records |
| `memory mandatory\|important` | set or clear flags |
| `memory index [--scope …] [--refresh]` | build or refresh search indexes |

## Tasks

| Command | Does |
|---|---|
| `task session-heads` | open and recent sessions |
| `task get-session --id ID` / `task get-task --id ID` | read one session or task |
| `task search --text T --page-size N --top-k N [--status S] [--session-id ID]` | search tasks |
| `task catalogue`, `task query`, `task schema` | tabular reads |
| `task export --id ID --output F` / `task export-session --id ID --output F` | export with full history |
| `task create-session`, `create-task`, `revise-*`, `progress-task`, `checkpoint-session`, `add-task-comment`, `complete-*`, `cancel-*`, … | create and update work (see `graphit task --help`) |
| `task set-task-commit` | link a task to a Git commit |

## Hub

| Command | Does |
|---|---|
| `hub projects --provider P` | remote projects you can see |
| `hub search --provider P --producer ID` | artifacts of a remote project |
| `hub install --provider P --producer ID --kind K --id ID [--version V] [--global]` | install |
| `hub install-local --source-dir D --producer ID --kind K --id ID --version V` | install from a folder |
| `hub install-native --provider P --producer ID --kind ast\|knowledge --id ID --version V` | install an indexed context |
| `hub list [--global]`, `hub update`, `hub sync`, `hub remove`, `hub forget` | manage installations |
| `hub content` | read installed or remote artifact files |
| `hub authored list\|review\|content` | artifacts authored in this project |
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
| `projects list\|show\|label-set\|label-unset\|maintain-checkout\|retire-checkout` | local project inventory |
| `git install\|sync\|remove` | register Git hooks |
| `git snapshot` / `git restore [<commit>]` | retry task/memory snapshot or restore |
