---
title: "Tasks"
description: "Sessions and tasks that keep agent work across conversations, agents and days."
---

# Tasks

Task keeps agent work outside the chat window, so it survives a closed conversation, a context
compaction or a switch to another agent.

- A **session** is one request from you: what to deliver, constraints and a strategy.
- A **task** is one piece of that request: title, description, priority, optional parent and
  dependencies, dates, acceptance criteria, a progress line, notes and an optional Git commit.

Status is `open`, `in_progress`, `completed` or `cancelled`, for both. Setting a task to
`in_progress` records who is working on it. Nothing is locked: the last write wins, and any agent
can pick up any task. A task is **ready** when all its dependencies are completed, and **blocked**
otherwise.

## How agents use it

1. You ask for something. The agent finds a related open session and resumes it, or creates one.
2. It breaks the work into tasks, sets one `in_progress` and records progress as it goes.
3. Another agent, or a new conversation, reads the session and continues from the last progress
   and next step.
4. Finished tasks are completed; the session is completed when the request is delivered.

Ask "what were we working on?" in a new conversation and the agent reads the open sessions.

## Progress and notes

A note is either:

- **progress** (default) — replaces the record's progress line and next step in place;
- a comment of kind `note`, `decision`, `problem`, `lesson` or `knowledge` — appended.

`get` with history returns the last 50 events (create, edit, status change, comment).

## From the CLI

```bash
graphit task find --kind session --status open        # open sessions
graphit task find "parser" --status in_progress        # ranked search over tasks
graphit task get <id> --history --comments

# create a session, then a task in it
graphit task save --kind session --title "Speed up indexing" --description "..."
graphit task save --kind task --session-id <session-id> --title "Profile the parser" \
  --acceptance "flamegraph attached" --depends-on <task-id>

graphit task save --id <task-id> --status in_progress
graphit task note <task-id> "Parser is 70% of wall time" --next-step "try incremental parse"
graphit task note <task-id> "Keep tree-sitter; switch to incremental" --kind decision
graphit task save --id <task-id> --status completed --commit <full-sha>

graphit task export --output tasks.json                # every session and task as JSON
```

Writes print `{id, status}`. Fields you do not pass are kept.

## In the web UI

**Now** (the home page) shows the active sessions with their progress and next step, the tasks in
progress, and the tasks that are flagged or waiting on others. With a Broker account, *Working now*
adds, live, the sessions other people's agents are working on in the same project, next to yours
(see [Live activity](daemon-and-ui.md#live-activity)). **Work** lists sessions and tasks;
open one to read its plan, acceptance criteria, notes and history. From there you can change a
task's status (cancelling asks first), flag it for attention, add a note, decision, problem or
lesson, or post a progress update with the next step for the agent. These are the same operations
as `graphit task save` and `graphit task note`.

![Task detail with its done-when criteria, the task it waits for and the agent's notes](../site/assets/code-evidence.jpg)

## Branches and teams

Tasks follow the project version: each branch has its own view, and with Git hooks installed the
task state is snapshotted with each commit and restored on checkout (see
[Configuration](configuration.md#git-hooks)). With [remote storage](remote-sharing.md), several
machines share the same tasks.
