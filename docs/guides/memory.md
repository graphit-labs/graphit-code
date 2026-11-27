---
title: "Memory"
description: "Durable project and personal memory for facts, decisions, conventions and corrections."
---

# Memory

Memory keeps what an agent learned so the next session does not start from zero: a decision you
made, a correction you gave, a project convention, a procedure that worked.

## Two scopes

| Scope | Holds | Shared with |
|---|---|---|
| **project** | facts about this codebase: architecture decisions, conventions, gotchas | everyone working on the project (and, with remote storage, the team) |
| **user** | your personal preferences and habits, across all projects | only you |

Project memory follows the project version: each branch has its own view, and with
[Git hooks](git-hooks.md) installed, memory is snapshotted with commits and restored on checkout.
User memory is independent of projects and branches.

## Records

Each record has a title, a Markdown body, a classification (`fact`, `decision`, `convention`,
`correction`, `skill`, `tension`) and optional tags. Two flags matter:

- **mandatory** — loaded into every agent session at start (keep these few and short);
- **important** — marks a record as high priority; searches and lists can filter by it.

Edits keep the full revision history; deleted records keep their history too.

Do not store secrets or personal data in project memory.

## How agents use it

Agents installed by `graphit init` are instructed to search memory when a question comes up and
to save durable lessons and corrections. Mandatory records reach them automatically through the
session hooks. You can simply tell the agent "remember that…".

## From the CLI

```bash
graphit memory search "release process"
graphit memory search "naming" --scope user --classification convention
graphit memory list --mandatory
graphit memory get --id <id>
graphit memory history --id <id>
```

`memory create`, `update`, `delete`, `mandatory` and `important` change records; see
`graphit memory <command> --help`. Search modes are `fts` (default), `semantic` and `hybrid`.

## In the web UI

**Project memory** and **Personal memory** let you browse, search, edit and review the history of
records.

## Dream (optional)

Dream is a background job that reviews and consolidates memory while you are idle. It is off by
default; see [AI models](ai-models.md#dream).
