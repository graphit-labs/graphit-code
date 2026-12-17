# Process and daemon

## The daemon

One daemon runs per installation. It owns every long-lived activity: the HTTP listener, project
supervision, watchers, indexing and embedding jobs, the model server, Dream and Now. The CLI and
the MCP proxy are short-lived clients.

The process is composed in `graphit-app` (`foreground_source.rs`); `graphit-daemon` supplies the
building blocks. "Foreground" in module names means "owned by the running daemon", as opposed to
the `*_entry.rs` CLI client modules.

**Startup.** A CLI command that needs the daemon calls `ensure_source()`. Under
`<global>/daemon-start.lock` the launcher asks a running daemon for its status, or starts the OS
user service (systemd user unit, launchd agent or Task Scheduler task; on Linux without a user
manager, a detached process). The service runs `graphit daemon --managed`, which takes
`daemon.pid`, creates the runtime key, binds the listener (`mcp.host`, default `127.0.0.1`;
`mcp.port`, default ephemeral) and, when `ui.port` is set, a second listener for the web UI
(`ui.host`, default `mcp.host`), then publishes `<global>/daemon/mcp.json` with the MCP
listener's address. `graphit daemon
foreground` runs the same thing in a terminal. Shutdown removes the discovery file and key.

## Listeners and probes

One router serves both listeners (`source_server::serve_composed`). Without `ui.port` one
listener serves everything. With it, `source_server/surface.rs` splits the routes: the MCP
listener serves the machine surface (`/mcp`, `/admin/*` including `/admin/mcp` and the CLI's
daemon, project, package and role routes, `/roles/*`, `/.well-known/*`, the native
`/api/graphs/*`, `/api/tasks/native/*`, `/api/git/records` and `/api/now/subscribe`) and the UI listener everything
else (pages, `/auth/*`, the browser `/api/*`, including a Live run's per-turn MCP bridge, which the
run reaches on the UI listener); a route outside a listener's surface answers 404. The local UI's
origin checks and the URL `graphit ui` opens use the UI listener's address.

`/healthz` and `/readyz` (`source_server/probes.rs`) are merged after the UI origin and MCP OAuth
layers, so they answer any `Host` without credentials and on both listeners. Readiness is 503
`stopping` once the daemon's stop token is cancelled and `projects_unavailable` when the live
project selection cannot be read.

## Project supervision and indexing

A `ProjectSupervisor` (`graphit-daemon/src/supervisor.rs`) runs per project, checkout and
version. It starts a watcher, queues a full rescan, and runs one indexing pass at a time; changes
that arrive meanwhile form the next batch. Interactive reads pre-empt background indexing.
`graphit projects maintain-checkout | retire-checkout` start and stop supervisors.

Watchers (`watcher.rs`, `notify`) watch only directories allowed by the ignore files, plus control
files (`.graphit/project.json`, ignore files, profile directories); changes are debounced for
200 ms. A change to a control file triggers a rescan.

**AST pass** (`graphit-app/src/foreground_ast_sources/`, parsing in `graphit-ast`), per changed
file: store the source row, parse with Tree-sitter or ANTLR using the language profile, replace the
file's corpus rows (searchable now), and republish the file's part of the code graph. Afterwards a
SCIP job in Docker, when available, enriches cross-file references. Stock profiles live in
`crates/graphit-ast/profiles/queries/`; user and project profiles layer on top.

**Knowledge pass** (`foreground_knowledge_sources.rs`, `graphit-knowledge`): compile each changed
document (Markdown via `pulldown-cmark`, YAML front matter, links resolved to slugs) and publish
its row. The default slug is derived from the source path; front matter `id` makes it stable.

**Embeddings** are attached later by background loops for AST, Knowledge, Task and Memory rows
(see [Storage layout](storage_layout.md#lance-datasets)). `graphit index status` reports the phases;
`graphit index run` requests a pass.

## Child processes

`graphit-process` runs external processes (agent CLIs, Docker indexers, Git hooks, service
managers, the model server) on `tokio::process` and `process-wrap`. Each child gets an explicit
environment, no shell, and its own process group (Unix) or Job Object (Windows):

- `run` writes finite stdin, streams stdout and stderr to a sink in order with per-stream byte
  limits (optionally keeping a transcript), and ends on exit, cancellation or the request
  deadline. A context without a deadline runs a long-lived service until its cancellation.
- On early stop the tree gets SIGTERM, then a kill after `termination_grace`; when the leader
  exits, the rest of its tree is killed the same way. Dropping the run kills the tree.
- `run_inherited` does the same with caller-chosen stdin/stdout (Git hooks); `spawn_detached`
  starts the Linux daemon in its own session and either commits it or stops it.

Concurrency limits belong to callers (for example the daemon admits four default-agent runs at a time).

**Agent CLIs.** Graphit never calls an LLM API itself. Live search, helper agents
and Dream launch an installed agent CLI and decode its streaming output (`graphit-ai`
`cli_provider.rs`): `claude`, `codex`, `cursor-agent`, `opencode`, `kiro-cli`, `agy`, `qwen`,
`kimi`, `copilot`, `grok`; ACP is used for OpenCode and Kiro.

**Model server.** `graphit-model-server` runs the GGUF embedding (EmbeddingGemma) and rerank
(BGE v2-m3) models via llama.cpp in a separate process, so native crashes and memory stay out of
the daemon. The daemon spawns it, hands it a secret on stdin, reads its loopback address from
stdout and calls it over tarpc. Weights are verified before loading; models unload after
`models.idle_timeout_seconds`. Embedding and rerank can instead be `direct` (a remote API) or
`broker`, chosen per provider in one place (`graphit-auth/src/services.rs`) and executed by
`graphit-app/src/embedding_service.rs` and `search_rerank.rs`. The daemon starts the model server
only for a local provider whose service is `local`; under a Broker it never starts or calls it.

## Background services

| Service | Owner | What it does |
|---|---|---|
| AST and Knowledge sources | `foreground_ast_sources/`, `foreground_knowledge_sources.rs` | indexing passes |
| Memory and Task embeddings | `foreground_memory_jobs.rs`, `foreground_task_embeddings.rs` | attach vectors |
| Dream | `foreground_dream.rs`, `graphit-daemon/src/dream*` | idle-time memory consolidation ([Records](records.md#dream)) |
| Now | `foreground_now/`, `graphit-daemon/src/{project_now,now_publisher,now_subscription}.rs` | share each project's live activity through the Broker |
| Broker inventory | `graphit-daemon/src/broker_inventory.rs` | publish this installation's project inventory |

`graphit tray` (Linux) is a separate process that drives daemon and sign-in controls; it owns no
data.
