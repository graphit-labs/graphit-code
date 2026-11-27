# Process and daemon

## The daemon

One daemon runs per installation (global directory). It owns every long-lived activity: the HTTP
listener (MCP, admin, browser APIs), project supervision, watchers, indexing and embedding jobs,
the model server child, Dream and Now. The CLI and MCP proxy are short-lived clients.

The process is composed in `graphit-app` (`foreground_source.rs`, `ForegroundSource`);
`graphit-daemon` supplies its building blocks. "Foreground" in module names means "owned by the
running daemon process", as opposed to `*_entry.rs` CLI client modules.

### Startup

1. A CLI command that needs the daemon calls `ensure_source()` (`graphit-app/src/cli.rs`). The
   launcher (`daemon_launcher.rs`) takes `<global>/daemon-start.lock`, asks a running daemon for
   status, and otherwise starts the OS user service. On Linux, when no user service manager is
   available, it falls back to a detached process.
2. The service runs `graphit --global-dir <dir> daemon --managed`. `ForegroundSource::start_and_publish`
   acquires `daemon.pid`, creates the runtime key (`<global>/daemon/mcp.key`, 32 random bytes as
   hex, kept in memory and deleted on stop), binds the listener (config `mcp.host`, default
   `127.0.0.1`, must be loopback or an explicit wildcard; `mcp.port`, default ephemeral), and
   publishes `<global>/daemon/mcp.json = {pid, address}`.
3. `graphit daemon foreground` runs the same composition in the terminal.

Shutdown removes the discovery file before the key and joins every owner.

### OS service

`graphit-daemon/src/services.rs`, `control.rs`. Service name: `<brand>-daemon-<sha256 of the
global path>`.

| Platform | Mechanism | Notes |
|---|---|---|
| Linux | `systemctl --user` unit | `Restart=on-failure`, `KillMode=mixed`, `WorkingDirectory=<global>`; fills `XDG_RUNTIME_DIR`/`DBUS_SESSION_BUS_ADDRESS` when missing |
| macOS | launchd agent (`launchctl bootstrap gui/<uid>`) | `RunAtLoad`, `KeepAlive{SuccessfulExit=false}` |
| Windows | Task Scheduler (`schtasks`) | least privilege, restart every minute; optional logon trigger |

`graphit daemon start|stop|restart|status|install [--login]|uninstall` drive these. Daemon
control over HTTP (`POST /admin/daemon`, ops `status|stop|open_ui`) requires the runtime bearer
and rejects browser `Origin` headers.

## Project supervision

`graphit-daemon/src/supervisor.rs`. A `ProjectSupervisor` exists per
`(project id, checkout path, version)`:

- On start it launches the watcher and queues a full rescan.
- It runs **one producer call at a time**; changes arriving meanwhile accumulate into the next
  batch. Each call receives a stop token, a background token and a source-preemption token so
  interactive reads can pre-empt indexing.
- `ProjectRescanHandle::{request_rescan, request_records}` lets other components ask for
  another pass; repeated requests coalesce.
- `ProjectSupervisors::reconcile` starts/stops supervisors as checkouts are maintained or
  retired (`graphit projects maintain-checkout` / `retire-checkout`, `/admin/projects`).
  Inactive checkouts are parked.

`project_bootstrap.rs` loads the identity, inspects Git, selects the version and records the
checkout in `project-inventory.json`; it never changes the Git checkout.

### Watchers

`graphit-daemon/src/watcher.rs`, built on `notify` + `notify-debouncer-full`:

- One native watcher per process; directories are watched non-recursively, descending only
  into directories allowed by `.astignore`/`.wikiignore`, plus control files
  (`.graphit/project.json`, profile directories, ignore files, `.gitignore`).
- Debounce: 200 ms (`SOURCE_WATCH_DEBOUNCE` in `foreground_source.rs`).
- Queue: ≤ 16 batches of ≤ 256 paths; overflow degrades to a rescan flag.
- `ChangeBatch {paths, rescan, records_changed, controls_changed, error}`.

## Child processes

`graphit-process` owns every external process (agent CLIs, Docker SCIP indexers, Git, the model
server):

- `ProcessHost` (`host.rs`) — a dedicated thread (`graphit-process-host`) with a single-threaded
  Tokio runtime; `HostLimits{slots, blocking_threads}` caps concurrent children.
- `supervisor.rs::run` — bounded command with captured or streamed output. Children get an
  explicit environment (`env_clear`), `KillOnDrop`, their own process group on Unix, a Job Object
  on Windows. Cancellation sends SIGTERM to the group, waits `termination_grace`, then kills.
- `service.rs` — long-running children (model server): finite startup deadline, then lifetime
  tied to host cancellation or explicit `ServiceStop`.
- `detached.rs` (Linux) — `setsid` child with null stdio, used for the fallback daemon launch.

## Local model server

`graphit-model-server` (`graphit-daemon/src/bin/graphit-model-server.rs`) runs GGUF embedding and
rerank models in a separate process so native crashes and memory stay out of the daemon.

```mermaid
sequenceDiagram
    participant D as Daemon (ModelChild)
    participant M as graphit-model-server
    D->>M: spawn with installation path; stdin = 64-hex runtime key, EOF
    M->>D: stdout JSON line {"address":"127.0.0.1:<port>"}
    D->>M: tarpc over TCP (length-delimited bincode)
    Note over D,M: embed(cred, slot, config_id, input, texts)<br/>rerank(cred, slot, config_id, query, documents)<br/>refresh(cred, config_ids) / shutdown(cred)
```

- Every call carries the credential (constant-time compare). Limits (`ChildOptions::standard`):
  30 s startup/shutdown, 4 connections, 1 active native worker, 32 MiB frames, 2 048 texts.
- Model slots come from the `daemon.models` config: model id/revision, manifest, backend
  (`gguf-embeddinggemma2` or `gguf-bge-reranker-v2-m3`), threads, queue capacity.
- Weights are verified, then snapshotted under `<global>/tmp` while loaded (not the OS temp,
  which may be RAM-backed). Models unload after `models.idle_timeout_seconds` (default 300).
- A dropped connection cancels its in-flight native work.

See [AI](ai.md) for how embedding requests are routed to local, direct or Broker providers.

## Background services

| Service | Owner | What it does |
|---|---|---|
| AST sources | `foreground_ast_sources/` | parse/publish files, SCIP jobs, embeddings ([AST](ast-pipeline.md)) |
| Knowledge sources | `foreground_knowledge_sources.rs` | compile/publish documents ([Knowledge](knowledge.md)) |
| Memory / Task embeddings | `foreground_memory_jobs.rs`, `foreground_task_embeddings.rs` | attach vectors to records |
| Dream | `foreground_dream.rs` + `graphit-daemon/src/dream*` | idle-time Memory consolidation ([Records](records.md#dream)) |
| Now | `foreground_now/` + `graphit-daemon/src/{project_now,now_publisher,now_subscription}.rs` | presence snapshots via Broker |
| Broker inventory | `graphit-daemon/src/broker_inventory.rs` | `GET/PUT <broker>/v1/instances/<id>/inventory` |

### Now (presence)

"Now" is a live summary of what is happening in each project, shared between installations
through the Broker's presence service.

- `project_now.rs` builds `NowLocal{project_id, generated_at, sections{tasks, sessions,
  memories, knowledge}}`; each section has `availability`, up to 20 `items`, `total`, `has_more`.
- `now_publisher.rs` opens a WebSocket to `<presence>/v1/realtime`, sends
  `{op:"publish", instance_id, project_id, version, snapshot}`, and republishes every half
  heartbeat timeout announced in the server's `welcome`.
- `now_subscription.rs` sends `op:"subscribe"`/`heartbeat` and receives
  `{type:"snapshot", project_id, instances:[...]}`; the UI reads it via `/api/now/subscribe`
  (NDJSON).

## Tray

`graphit tray` (Linux only, `tray_entry.rs`) is a separate ksni/D-Bus process that drives daemon
and auth controls; it owns no stores.
