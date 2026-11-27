---
title: "Getting started"
description: "Install Graphit Code, initialize a project, connect an agent and verify the setup."
---

# Getting started

## 1. Install

```bash
# Linux x86-64 or macOS Apple Silicon
curl -fsSL https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.sh | sh

# Choose a directory or a release
curl -fsSL https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.sh | sh -s -- --dir ~/.local/bin --version <tag>
```

```powershell
# Windows x86-64
irm https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.ps1 | iex
```

The PowerShell script accepts `-Dir` and `-Version` when run as a file, or `GRAPHIT_INSTALL_DIR`.

The release contains `graphit`, `graphit-model-server` and a `graphit-runtime` directory (plus
DLLs on Windows). Keep them together; copying only `graphit` elsewhere breaks it. Add the install
directory to `PATH` — your agent must be able to find `graphit` too.

Check it:

```bash
graphit --version
```

## 2. Initialize a project

```bash
cd your-project
graphit init
```

`init`:

- creates `.graphit/project.json` with a stable project ID and name (commit this file);
- starts the per-user daemon if it is not running and starts indexing code and docs;
- installs Git hooks when the folder is a Git repository (Git is optional);
- writes the agent integration: MCP server entry, Graphit instructions, skills, helper agents and
  context hooks.

Pick the agent with `--agent`. Without it, `init` uses the configured agent, or Codex on a fresh
installation:

```bash
graphit init --agent claude      # claude, codex, cursor, kiro-v3, opencode, antigravity, qwen, kimi
```

Other options: `--project-dir <dir>` to initialize another folder, `--name` and `--project-id` to
set the identity of a new project. Running `init` again is safe: it keeps the existing identity and
settings and repairs the integration.

A clone of a project that already has `.graphit/project.json` keeps the same project ID, so all
checkouts and worktrees of a repository share one identity.

## 3. Open the agent

Start a **new** agent session in the project. Some agents need a one-time approval of the new hooks
or workspace (Codex: `/hooks`; Claude Code: workspace trust). The per-agent steps are in
[Agent integration](agents-integration.md).

Ask the agent something like "which Graphit tools do you have?" and then a real question about the
code. It should search with Graphit and read source through it.

## 4. Check that indexing works

```bash
graphit daemon status
graphit index status
graphit ast search "main" --mode fts
graphit knowledge search "install"
```

Indexing is progressive: each file becomes searchable as soon as it is processed, so results
appear before the whole project is done. Lexical search (`--mode fts`) needs no model.

## 5. Optional: semantic search

```bash
graphit models install embeddinggemma2
```

This downloads a pinned 558 MB embedding model (EmbeddingGemma) and enables semantic and hybrid
search for code, docs, memory and tasks. Vectors are computed in the background. See
[AI models](ai-models.md) for reranking, GPU use and remote embedding APIs.

## 6. Optional: the web UI

```bash
graphit ui
```

Opens the Observatory in your browser: code map, wiki, memory, tasks and daemon status. See
[Daemon and web UI](daemon-and-ui.md).

## Remove or uninstall

```bash
graphit remove --agent codex   # withdraw one agent's integration, keep the project
graphit remove                 # remove the project integration and .graphit/project.json
graphit uninstall              # stop the daemon and remove the installation and its local data
```

`uninstall` keeps project files in your repositories. A binary installed by a package manager or
built from source is left in place.

## Next steps

- [Configuration](configuration.md) — settings, modules, ignored files.
- [Code investigation](code-investigation.md), [Knowledge](knowledge.md), [Memory](memory.md),
  [Tasks](tasks.md), [Hub](hub.md).
- [Troubleshooting](troubleshooting.md) if something does not work.
