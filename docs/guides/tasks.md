---
title: "Tasks"
description: "Sessions and tasks that let agents plan, track, hand off and finish work across conversations."
---

# Tasks

Task keeps agent work outside the chat window, so it survives a closed conversation, a context
compaction or a switch to another agent.

## Sessions and tasks

- A **session** captures one request from you: what to deliver, constraints and the plan. When the
  request changes, the session is revised rather than replaced. Checkpoints record progress and the
  next step.
- A **task** is one verifiable piece of that request. Tasks have a priority, optional parent and
  dependencies, start/end/due dates, acceptance criteria, progress notes and comments. A task can be
  linked to the Git commit that delivered it.

Typical flow, driven by the agent:

1. You ask for something. The agent looks for a related open session and resumes it, or creates a
   new one.
2. It breaks the work into tasks, works on them and records progress.
3. Another agent (or a sub-agent) can pick up a task with the session and task IDs.
4. When the tasks are done, the agent completes the session. Unfinished work stays open and can be
   resumed later.

Ask the agent "what were we working on?" in a new conversation and it reads the open sessions.

## From the CLI

```bash
graphit task session-heads                       # open and recent sessions
graphit task get-session --id <session-id>
graphit task get-task --id <task-id>
graphit task search --text "parser" --page-size 10 --top-k 10
graphit task export --id <task-id> --output task.json
graphit task export-session --id <session-id> --output session.json
```

Tasks can also be created and updated from the CLI; run `graphit task --help` for the full list.

## In the web UI

- **Sessions** — each request with its description, checkpoints and linked tasks.
- **Tasks & evidence** — task details, acceptance criteria, comments and history.
- **Gantt** (`/task/gantt`) — tasks with dates on a timeline.

![Task detail with acceptance checks and linked records](../site/assets/code-evidence.jpg)

## Branches and teams

Tasks follow the project version like [Memory](memory.md): with [Git hooks](git-hooks.md), task
state is snapshotted with commits and restored on checkout. With [remote storage](remote-sharing.md),
several machines share the same tasks.
