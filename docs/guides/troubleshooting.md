---
title: "Troubleshooting"
description: "Fixes for common installation, daemon, agent, indexing, search, sign-in and Git hook problems."
---

# Troubleshooting

Start with a quick look at the state:

```bash
graphit --version
graphit daemon status
graphit index status
graphit config list
graphit account list
```

Command errors name the cause; read them first. Outputs redact secrets, but do not paste tokens or
cookies into bug reports.

## Installation

| Problem | Fix |
|---|---|
| `graphit: command not found` | Add the install directory to `PATH` — also for the agent app, which may not read your shell profile. |
| Missing `.so` / `.dylib` / `.dll` | The release was split up. Reinstall; keep `graphit`, `graphit-model-server` and `graphit-runtime` together. |
| `--help` works but models fail | Check the installed model (`graphit models install …`) and GPU driver; `--help` loads nothing. |

## Daemon

| Problem | Fix |
|---|---|
| Daemon does not start | Read the error and your service manager's log. Check that `~/.graphit` belongs to you and is private. |
| Two daemons fight | Do not run `daemon foreground` while the service is running. Use `graphit daemon stop` first. |
| `graphit ui` prints a URL but no browser opens | Open the URL yourself; the desktop opener failed. |
| UI port changed | The default port is random. Use `graphit ui --no-open`, or set `mcp.port`. |
| Tray icon missing | Needs a StatusNotifier/AppIndicator host (GNOME: AppIndicator extension). |
| Changed setting has no effect | Listener, browser and `ai.cli` settings need `graphit daemon restart`. Check which layer wins with `graphit config get <key>`. |

Never delete lock files or data folders under `~/.graphit` to force things; stop the daemon with
the CLI instead.

## Agent does not use Graphit

1. Start a **new** session — hooks and MCP load at start.
2. Approve hooks where required (Codex `/hooks`, Claude Code workspace trust); see
   [Agent integration](agents-integration.md).
3. Check that the agent can run `graphit` (its `PATH`, and `GRAPHIT_GLOBAL_DIR` if you use a custom
   installation).
4. Re-run `graphit sync --agent <name>`. If it reports a conflict, you edited a generated file;
   restore it or move your change to `.graphit/rules/`.
5. A sub-agent with a restricted tool list needs the `graphit_*` tools allowed.

## Missing search results

1. Indexing may still be running: `graphit index status`. Files become searchable one by one.
2. Try `--mode fts` — semantic search needs an embedding model and finished vectors.
3. Check ignore files, `knowledge.docs_dir`, `knowledge.extensions` and grammar settings
   ([Configuration](configuration.md), [Languages and parsers](languages-and-parsers.md)).
4. Check you are on the right project and version (`--project-dir`, `graphit projects list`).
5. Use `graphit ast schema` before writing Cypher; an engine error is not "no results".
6. `graphit index run` requests a rescan.

## Semantic search or rerank errors

- Semantic/hybrid needs `graphit models install embeddinggemma2` (or a remote/Broker embedding
  service). Graphit reports the error rather than silently switching to lexical search.
- Reranking is off until `search.rerank=true`; installing the model is not enough.
- `auto` device may legitimately pick CPU; an explicit `cuda` fails if the GPU is unavailable.
- Memory use: local models unload after 300 s idle. GPU offload still uses some RAM.
- A Broker provider never falls back to local models; check that the Broker offers the service.

## Docker indexers

Check that Docker runs for your user, that you are logged in to private registries, and the image
names in `ast.scip.parsers`. `GRAPHIT_AST_SCIP_PULL_POLICY=missing` avoids pulling on every run;
`never` requires images to be present. Without Docker, built-in parsers are used.

## Sign-in and access

| Problem | Fix |
|---|---|
| "Invalid sign-in form" in the browser | The login expired or the daemon restarted. Start again from `graphit ui`. |
| Signed in but a project is denied | Your Broker account lacks access to that project; ask the Broker admin. |
| Permission change not visible yet | Tokens are checked until they expire; wait for expiry or sign in again. |
| Browser session lost | Sessions live in daemon memory; sign in again after a restart. |
| S3 errors | Check the provider (`graphit provider show`), credentials and bucket access. Graphit never falls back to local storage on errors. |

## Tasks

- A session cannot be cancelled while it has open tasks: complete or cancel each task first.
- If an update is rejected because the task changed, read it again (`graphit task get-task`) and
  retry with the current state.

## Git hooks

- Git older than 2.54 is not supported for hooks.
- A failing `post-commit` step does not undo the commit. Fix the error, then `graphit git snapshot`.
- After a checkout failure, `graphit git restore`.
- New events in `githooks` need `graphit git sync`.

## Getting help

Search or open an issue at
[github.com/graphit-labs/graphit-code](https://github.com/graphit-labs/graphit-code/issues) with the
command, the error, `graphit --version` and your OS.
