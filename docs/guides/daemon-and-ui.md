---
title: "Daemon and web UI"
description: "Run the background daemon, open the web UI, list projects and use the Linux tray."
---

# Daemon and web UI

## The daemon

One daemon per user installation does the background work for all your projects: it watches
files, indexes code and docs, computes embeddings, and serves MCP and the web UI. CLI commands
that need it start it automatically.

```bash
graphit daemon status
graphit daemon start | stop | restart
graphit daemon foreground          # run in the terminal (debugging); Ctrl+C stops it
```

Stopping keeps all data. Use either the service or a foreground daemon, not both.

The daemon runs as an OS user service (systemd user unit on Linux, LaunchAgent on macOS, Task
Scheduler on Windows); no administrator rights are needed. On Linux without a user service
manager it starts as a detached process.

```bash
graphit daemon install [--login]   # register the service (and start it at login)
graphit daemon login enable | disable
graphit daemon uninstall
```

It listens on `127.0.0.1` and a random free port (`mcp.host`, `mcp.port`). `graphit ui --no-open`
prints the current URL; set a fixed port with `graphit config --global set mcp.port 8081` and
restart. Logs go to your service manager (for example `journalctl --user`); set `RUST_LOG=debug`
for more detail.

## Projects

```bash
graphit projects list [name]                 # known projects, versions and checkouts
graphit projects label-set --project-id <id> --key team --value payments
graphit projects retire-checkout --project-id <id>     # stop work for this checkout, keep its data
graphit projects maintain-checkout --project-id <id>   # resume it
```

Labels group projects for filtering in the UI.

## The web UI

```bash
graphit ui            # open in your browser
graphit ui --no-open  # print the URL
```

Locally it opens without sign-in. When your active account is on a Graphit Broker, the UI signs you
in through the Broker and shows the projects you can access. Choose the project and version in the
header.

| Area | Pages |
|---|---|
| Engineering | Workspace, Sessions, Tasks, Live search |
| Project context | Code intelligence, Knowledge, Project memory, Personal memory |
| Shared ecosystem | Hub registry, Installed libraries, Project artifacts, Publish artifacts, Code contexts, Knowledge contexts |
| Operations | Projects, Daemon, Dream |

The Gantt chart of dated tasks is at `/task/gantt`. Live search, when an agent CLI is available,
runs a temporary agent over selected installed contexts.

## Linux tray

`graphit tray` adds a tray icon with status, start/restart, **Open interface**, Broker login and
**Quit and stop daemon**. It needs a StatusNotifier/AppIndicator host (GNOME: the AppIndicator
extension).

## Live activity

`graphit now --provider <broker> --project-id <id>` follows a project's live activity (instances
and versions in use) through a Graphit Broker.
