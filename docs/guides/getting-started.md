---
title: "Getting started"
description: "Install Graphit Code, initialize a project, connect an agent and check that it works."
---

# Getting started

## 1. Install

```bash
# Linux x86-64 (needs curl and xz) or macOS Apple Silicon
curl -fsSL https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.sh | sh

# Pick a directory or a release
curl -fsSL https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.sh | sh -s -- --dir ~/.local/bin --version <tag>
```

```powershell
# Windows x86-64 (as a file the script also takes -Dir and -Version)
irm https://raw.githubusercontent.com/graphit-labs/graphit-code/main/install.ps1 | iex
```

The release contains `graphit`, `graphit-model-server` and a `graphit-runtime` folder (plus DLLs
on Windows). Keep them together and add the folder to `PATH`, for your shell and for your agent
app. Check with `graphit --version`. Update later with `graphit self-update`.

## 2. Initialize a project

```bash
cd your-project
graphit init                  # your default agent; OpenCode when none is configured
graphit init --agent claude   # see the agent list in agents-integration.md
```

`init`:

- creates `.graphit/project.json` with a stable project ID and name (commit this file);
- starts the per-user daemon, which indexes code and docs in the background;
- makes the **local provider** the active one on a fresh installation: no account, no download.
  Once you install a local model (step 5), it embeds code, docs, memory and tasks with it;
- registers Git hooks when the folder is a Git repository (Git is optional);
- writes the agent integration: MCP server, instructions, module skills, helper agents and hooks.

Run `init --agent <name>` once per agent you use in the project, on any machine: each run adds
that agent's integration and keeps the others. The first `init` on a machine also sets its
[default agent](configuration.md#what-lives-where), the one Graphit itself runs for Live search
and Dream; the daemon starts without one.

Running `init` again is safe: it keeps the identity and repairs the integration. Clones and
worktrees that share `.graphit/project.json` share one project ID and its data.

With a [Graphit Broker](remote-sharing.md#option-2-graphit-broker), pass its URL:

```bash
graphit init --broker https://broker.example.com   # add --device to sign in with a code
```

`init` then signs you in, and the Broker becomes the installation's one provider, replacing the
local one (`init` says what it replaced): it serves embedding and rerank, so no local model is
needed or used. A server signs in with a Broker service credential instead of a browser:
`graphit init --broker https://broker.example.com --service-credential-file /etc/graphit/credential`.

## 3. Open the agent

Start a **new** agent session in the project. Some agents ask once to trust the new hooks (Codex:
`/hooks`; Claude Code: workspace trust); see [Agent integration](agents-integration.md). Ask
"which Graphit tools do you have?", then a real question about the code.

## 4. Check indexing

```bash
graphit daemon status
graphit index status
graphit ast search "main" --mode fts
graphit knowledge search "install"
```

Each file is searchable as soon as it is processed. Lexical search (`--mode fts`) needs no model.

## 5. Semantic search and the web UI

Without `--broker`, the local provider is active and the daemon downloads its models in the
background as soon as it starts: EmbeddingGemma (about 560 MB) for semantic search and the BGE
reranker (about 1.2 GB), from pinned sources with verified checksums. `init` does not wait; it
says the download started. Search answers with text matching until the models are ready, then
the indexes are embedded and semantic search fills in.

```bash
graphit models          # download progress, then the selected models
graphit ui              # open the web UI in your browser (Status shows the download too)
```

See [AI models](ai-models.md) and [Daemon and web UI](daemon-and-ui.md).

## Remove or uninstall

```bash
graphit remove --agent codex   # withdraw one agent's integration
graphit remove                 # remove the project integration and .graphit/project.json
graphit projects forget NAME --yes  # delete a removed project's local records and index
graphit uninstall              # stop the daemon, remove the installation and its local data
```

`remove` keeps the project's Memory, Task, Answers and index, so `init` in the same directory picks
them up again. `projects forget` deletes them for a project no checkout uses any more (as `projects
list` shows, with no directory); records a Broker keeps are not touched.

`uninstall` leaves your repositories alone. A binary installed by a package manager or built from
source stays in place.

## Next

[Configuration](configuration.md) · [Code investigation](code-investigation.md) ·
[Knowledge](knowledge.md) · [Memory](memory.md) · [Tasks](tasks.md) · [Hub](hub.md) ·
[Troubleshooting](troubleshooting.md)
