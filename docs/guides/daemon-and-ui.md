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
restart. To give the web UI its own port, set `ui.port` (for example `8080`, and `ui.host` for
another address): the UI and its `/api` and `/auth` routes move there, and `mcp.port` keeps MCP,
the CLI and the agents.

Both listeners answer two unauthenticated probes for monitors, load balancers and orchestrators,
whatever `Host` they send: `/healthz` (liveness) returns 200 `{"status":"ok"}` while the process
answers, and `/readyz` (readiness) returns 200 `{"status":"ready"}` while the daemon admits work
and 503 (`stopping`, `projects_unavailable`) otherwise. An indexing worker (`daemon.mode
worker`) has no listener; `graphit daemon status` reports it. Logs go to your service manager (for example `journalctl --user`); set `RUST_LOG=debug`
for more detail.

## Projects

```bash
graphit projects list [name]                 # known projects, versions and checkouts
graphit projects label-set --project-id <id> --key team --value payments
graphit projects retire-checkout --project-id <id>     # stop work for this checkout, keep its data
graphit projects maintain-checkout --project-id <id>   # resume it
graphit projects forget <name|id> --yes               # delete a project no checkout uses
```

Labels group projects for filtering in the UI.

A checkout that was deleted, moved, or lost its `.graphit` folder does not stop the daemon: it
starts with the other projects and names the skipped checkout in its log. A checkout deleted while
the daemon runs is left as it was indexed, and it is watched and rescanned again as soon as its
folder is back. Run `graphit init` in a checkout that lost its `.graphit` folder, and
`graphit projects retire-checkout --project-id <id> --project-dir <old folder>` for one that
is gone for good.

## The web UI

```bash
graphit ui            # open in your browser
graphit ui --no-open  # print the URL
```

Locally it opens without sign-in. When your active account is on a Graphit Broker, the UI signs you
in through the Broker and shows the projects you can access. Pick the project in the header; press
<kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>K</kbd> to jump to an area, a project, a session, a symbol, a
memory, an Answer or a docs page, or to search everything for what you typed.

| Area | What it is for |
|---|---|
| **Now** (home) | What agents are doing in this project: active sessions with progress and next step, tasks in progress, flagged or blocked tasks, recent memories and docs. With a Broker account, *Working now* also follows live what every signed-in installation's agents are doing, yours apart from other people's |
| **Work** | Sessions and tasks: read the plan and the activity, change a task's status, flag it, leave a note or a progress update |
| **Code** | Search the code, read a symbol's source next to its callers, calls and impact; graph queries under *Advanced query* |
| **Memory** | Project and personal memories: search, filter, read earlier versions, create, edit and delete |
| **Docs** | The project's documentation as a wiki, grouped by folder and searchable; *Ask in Live search* opens Live search for a question |
| **Search** | Everything at once: tasks, sessions, memories, Answers, docs and code, filtered by kind, owner and period, by relevance, recency or on a timeline; see [Search](search.md#in-the-web-ui) |
| **Answers** | Your [Answers](answers.md#in-the-web-ui) and the project's shared ones: read, select a passage to correct, clarify, expand or ask about it, follow the revisions as word diffs, share, unshare and delete |
| **Live search** | Ask a question about one or more projects; your default agent reads their code, docs, memories, tasks and sessions, read-only, shows each step and cites what it used as links; each answer is kept as one of your [Answers](answers.md) |
| **Hub** | With a Broker account: what is installed for this project and machine, and the catalogue to install from |
| **Status** | Daemon, indexing per project with *Rescan*, local models (their automatic download, then the device they run on), Dream, and how to connect an agent |

Live search runs your [default agent](configuration.md#what-lives-where), locally and with a Broker account,
choosing among the models that agent lists. When that agent has no headless mode or is not
installed, the Live page says so and names the agents that can. It never edits anything: the agent
gets Graphit's read-only tools and refused edits (see
[Agent integration](agents-integration.md#headless-runs-live-search-dream-and-role-runs)).
Searches last until the daemon restarts. Besides projects, a search can read a Hub code index or docs
set: *Ask with Live search* starts one with that release picked, from a Hub search result (its latest
version), from the version you read in place, or from an installed context. A release published on
your Broker but not installed here is read in place, without installing it. An agent connected over
MCP can run the same job itself with the `live-search` prompt.

![Live search: the agent's steps through code, docs, memory and tasks, then an answer with linked sources](../site/assets/code-live.jpg)

The UI shows only what this daemon offers: Hub appears with a Broker account, Answers when the
Answer module is on (refining them when the default agent can run), and Status
shows indexing and models for local daemons. With a Broker account, *AI keys* in
the account menu saves [your own AI key](remote-sharing.md#each-persons-ai-key), which your runs
then use instead of the server's. The UI works offline, in English and Brazilian Portuguese
(*Preferences* in the header), in light and dark themes, and from phone to wide screens.

## Linux tray

`graphit tray` adds a tray icon with status, start/restart, **Open interface**, Broker login and
**Quit and stop daemon**. It needs a StatusNotifier/AppIndicator host (GNOME: the AppIndicator
extension).

## Live activity

`graphit now --provider <broker> --project-id <id>` follows a project's live activity (instances
and versions in use) through a Graphit Broker.

In the web UI, the **Working now** section of Now shows the same feed while you are signed in
through a Broker account with presence read access to the project. Each installation whose daemon
is signed in to the Broker publishes its active sessions and tasks; the section lists yours (this
installation, *You*) apart from other people's (*Others*, named by the person whose installation it
is: their display name on the Broker, or else their username; a person with neither is shown by
installation only). When the
installations share the project's task store on the Broker, each one reports the same records, so a
session is listed once, with the installation whose agents own it, and a session left in progress by
an installation that is no longer online is not listed (it stays under *Active sessions*). Each entry
shows the tasks done, the task in progress and, when the session's record is readable here, the latest
progress note and next step. It updates without a reload (*Live*, or *Reconnecting…* after a
dropped connection) and an entry goes away when its session ends or its daemon stops.

![Now with a Broker account: your agents' sessions under You, and a teammate's under Others, by name](../site/assets/code-now.jpg)

The stream behind it is `POST /api/now/web/subscribe` (JSON lines). Besides the snapshot, each
line carries `viewer` (this installation's instance id and the signed-in user's actor) and
`agents` (each instance's runtime actor, the owner of what its daemon and agents write).
