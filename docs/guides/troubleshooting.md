---
title: "Troubleshooting"
description: "Fixes for common installation, daemon, agent, indexing, search, sign-in, MCP server artifact and Git hook problems."
---

# Troubleshooting

Start with the state:

```bash
graphit --version
graphit daemon status
graphit index status
graphit config list
graphit provider show
graphit account show
```

Errors name their cause; read them first. Outputs redact secrets, but never paste tokens or cookies
into bug reports.

## Installation and daemon

| Problem | Fix |
|---|---|
| `graphit: command not found` | Add the install folder to `PATH`, also for the agent app, which may not read your shell profile. |
| Missing `.so` / `.dylib` / `.dll` | The release was split up. Reinstall and keep `graphit`, `graphit-model-server` and `graphit-runtime` together. |
| Daemon does not start | Read the error and your service manager's log. `~/.graphit` must belong to you. |
| `the daemon cannot start: agent "…"` (or the service log says `not started`) | The configured `agent` is not a known agent, so the daemon is not started and the service is not restarted. `graphit config --global set agent <name>` corrects it. |
| A project is not indexed after its folder moved | The daemon skips checkouts it cannot find and logs `skipped unavailable checkout`. Run `graphit init` in the new folder. |
| Two daemons fight | Do not run `daemon foreground` while the service runs; `graphit daemon stop` first. |
| UI port changed | The default port is random. Use `graphit ui --no-open` or set `mcp.port` (or `ui.port` for a UI port of its own). |
| Live search names another agent than the configured one | The daemon reads `agent` when it starts; `graphit config set agent <name>` or `graphit daemon restart` makes it use the configured one. `graphit daemon status --json` shows the daemon's `agent`. |
| A setting has no effect | Listener and browser settings need `graphit daemon restart`; `graphit config set agent`/`ai.cli` restart a running daemon themselves. `graphit config get <key>` shows which layer wins. |

Never delete lock files or data folders under `~/.graphit`; stop the daemon with the CLI instead.

## The agent does not use Graphit

1. Start a **new** session; hooks and MCP load at start.
2. Approve hooks where required (Codex `/hooks`, Claude Code workspace trust).
3. Check the agent can run `graphit` (its `PATH`, and `GRAPHIT_GLOBAL_DIR` for a custom install).
4. Run `graphit sync --agent <name>`. A conflict means you edited a generated file; restore it or
   move your change to `.graphit/rules/`.
5. A sub-agent with a restricted tool list needs the `graphit_*` tools allowed.

## Missing search results

1. Indexing may still run: `graphit index status`. Files become searchable one by one.
2. Try `--mode fts`; semantic search needs an embedding model and finished vectors.
3. Check ignore files, `knowledge.docs_dir`, `knowledge.extensions` and grammar settings
   ([Configuration](configuration.md), [Languages and parsers](languages-and-parsers.md)).
4. Check the project and version (`--project`, `graphit projects list`).
5. Run `graphit ast schema` before writing Cypher; an engine error is not "no results".
6. `graphit index run` requests a rescan.

## Semantic search and rerank

- Semantic and hybrid search need an embedding model. With the local provider the daemon
  downloads it by itself; `graphit models` shows the download, its last error and the next retry
  (it retries with backoff after a network, disk-full or checksum failure). Until it is ready,
  search answers with text matching and says so (`"semantic": {"state": "none", …}`). On an
  offline machine, set `models.auto_download=false` and use
  `graphit models install embeddinggemma2 --file <path>`.
- Reranking stays off until `search.rerank=true`.
- `auto` may pick CPU; an explicit `vulkan` fails if no Vulkan GPU is available (Linux and Windows
  need the GPU driver's Vulkan loader; Graphit does not bundle one).
- Under a Broker (a Broker provider, or a session signed in through one) embedding and rerank
  run only at the Broker; Graphit never falls back to local models. A Broker without embeddings
  means no vectors (`embedding_service_unavailable`), without rerank no rerank
  (`rerank_service_unavailable`).

Docker indexers: Docker must run for your user, with `docker login` for private registries.
`GRAPHIT_AST_SCIP_PULL_POLICY=missing` avoids pulling every run. Without Docker, built-in parsers
are used.

## Sign-in and access

| Problem | Fix |
|---|---|
| "Invalid sign-in form" | The login expired or the daemon restarted. Start again from `graphit ui`. |
| A project is denied | Your Broker account lacks access to it; ask the Broker admin. |
| The web UI says "No project available" | The UI lists only the projects registered on the server it runs on, and with a Broker only those your account can read. On that server run `graphit projects list`; register a missing one with `graphit init` in its checkout. If it is listed there, ask the Broker admin for access. The page never says whether projects were hidden from you. |
| The web UI says "Projects didn't load" | The list itself failed: the Broker is unreachable or answered with an error. Check the server's connection to the Broker (`graphit provider show`) and retry. |
| Permission change not visible | Tokens are valid until they expire; wait or sign in again. |
| S3 errors | Check the provider (`graphit provider show`), credentials and bucket access. |

## MCP server artifacts

| Problem | Fix |
|---|---|
| `uv is not on PATH` (code `uv_missing`) | Server artifacts run through [uv](https://docs.astral.sh/uv/getting-started/installation/). Install it (`curl -LsSf https://astral.sh/uv/install.sh \| sh`, `winget install --id=astral-sh.uv` or `brew install uv`) where the daemon and the agent can find it on `PATH`, then retry. Nothing was installed. |
| Install or update fails in `uv sync … --locked --no-build` | The lock does not match `server.py`, a package has no wheel for this machine, or PyPI was unreachable. Nothing changed: the old release (if any) stays. Fix the artifact (`uv lock --script server.py`, wheels only) and publish a new version, or retry once the network is back. |
| Publish refuses the server | The error names the check: a missing or stale lock (`uv lock --script server.py`), another file in the folder, no docstring or PEP 723 block, a server that exits or does not answer `initialize`/`tools/list` within a minute (its stderr is quoted), or one that lists no tools. |
| `not publishable: no agent of this project runs it` | Run `graphit mcp add <name>`, then publish. |
| Entries for one name differ between agents | Make every agent's entry exactly `graphit mcp run <name>` (no extra arguments or environment), or rename the other server. |
| The agent cannot start the server | `graphit mcp run <name>` needs the folder in `.graphit/mcp/<name>` or `~/.graphit/mcp/<name>`; the first run without an environment syncs it, which needs the network once. |

## Git hooks

- Hooks need Git 2.54 or newer.
- The record hooks stay silent when the records followed Git and never fail `git commit`,
  `git checkout` or `git merge`; when they could not follow, one line on stderr names the cause and
  the command to run.
- After a failed `post-commit` step: `graphit git snapshot`.
- After a failed checkout restore: `graphit git restore`.
- New events in `githooks` need `graphit git sync`.

## Getting help

Open an issue at [github.com/graphit-labs/graphit-code](https://github.com/graphit-labs/graphit-code/issues)
with the command, the error, `graphit --version` and your OS.
