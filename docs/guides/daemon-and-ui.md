---
title: "Daemon and web UI"
description: "Run and manage the background daemon, open the Observatory web UI and use the Linux tray."
---

# Daemon and web UI

## The daemon

One daemon per user installation does the background work for all your projects: it watches
files, indexes code and docs, computes embeddings, serves MCP to agents and serves the web UI.
CLI commands that need it start it automatically.

```bash
graphit daemon status
graphit daemon start
graphit daemon restart
graphit daemon stop
```

Stopping keeps all data; the next command or `start` brings it back.

### Run as a service

The daemon is registered with your OS user service manager:

| OS | Manager |
|---|---|
| Linux | systemd user service |
| macOS | LaunchAgent |
| Windows | Task Scheduler (user task) |

```bash
graphit daemon install            # register the service
graphit daemon install --login    # …and start it when you log in
graphit daemon login enable       # or toggle login startup later
graphit daemon login disable
graphit daemon uninstall          # stop and unregister
```

No administrator rights are needed. On Linux without a user service manager, the daemon starts as
a detached process instead.

To run in the terminal (for debugging), use `graphit daemon foreground`; stop it with Ctrl+C.
Use either the service or a foreground daemon, not both.

### Listener

The daemon listens on `127.0.0.1` and a random free port by default (`mcp.host`, `mcp.port`).
Use `graphit ui --no-open` to get the current URL instead of bookmarking a port. Set a fixed port
with `graphit config --global set mcp.port 8081` and restart the daemon.

### Logs

Read the daemon output through your service manager (for example `journalctl --user` on Linux),
or stop the service and run `graphit daemon foreground` to see it in the terminal. Set `RUST_LOG`
(for example `RUST_LOG=debug`) for more detail.

### Projects

The daemon keeps an inventory of your local projects, checkouts and versions:

```bash
graphit projects list
graphit projects show <name-or-id>
graphit projects retire-checkout      # stop work for this checkout, keep its data
```

Labels (`graphit projects label-set`) group projects for filtering.

## The Observatory (web UI)

```bash
graphit ui            # open in your browser
graphit ui --no-open  # print the URL
```

Locally it opens without sign-in. When your active account is on a Graphit Broker, the UI asks you
to sign in through the Broker and shows the projects you have access to.

Choose the project and version in the header. Main areas:

| Area | Pages |
|---|---|
| Engineering | Workspace, Sessions, Tasks & evidence, Live search |
| Project context | Code intelligence, Knowledge, Project memory, Personal memory |
| Shared ecosystem | Hub registry, Installed libraries, Project artifacts, Publish artifacts, Code contexts, Knowledge contexts |
| Operations | Projects, Daemon, Dream |

The Gantt chart of dated tasks is at `/task/gantt`. Live search appears when agent features are
available; it runs a temporary agent session over selected installed contexts.

## Linux tray

```bash
graphit tray
```

Adds a tray icon with status, start/restart daemon, **Open interface**, Broker login for configured
profiles, and **Quit and stop daemon**. It needs a desktop session with a StatusNotifier/AppIndicator
host (on GNOME, the AppIndicator extension).

## Live Now view

`graphit now --provider <broker> --project-id <id>` follows the live activity of a project
(instances and versions in use) through a Graphit Broker.
