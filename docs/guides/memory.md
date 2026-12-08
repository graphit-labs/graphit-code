---
title: "Memory"
description: "Durable project and personal memory for facts, decisions, conventions and corrections."
---

# Memory

Memory keeps what an agent learned so the next session does not start from zero: a decision you
made, a correction you gave, a convention, a procedure that worked.

## Two scopes

| Scope | Holds | Shared with |
|---|---|---|
| `project` (default) | facts about this codebase | everyone on the project (and the team, with remote storage) |
| `user` | your preferences and habits, across all projects | only you |

Project memory follows the project version: each branch has its own view, and with Git hooks
installed it is snapshotted with commits and restored on checkout. User memory ignores projects
and branches.

## Records

A record has a title, a Markdown body, a classification (`fact`, `decision`, `convention`,
`correction`, `skill`, `tension`), tags, optional references to tasks, sessions, other memories or
Knowledge pages, and two flags:

- **mandatory** — delivered to every agent session at start (keep these few and short);
- **important** — high priority; searches can filter by it.

Every change bumps the revision and is kept in the history; deleted records keep their history.
The last write wins. Do not store secrets or personal data in project memory.

## How agents use it

Agents search memory when a question comes up and save durable lessons and corrections. Mandatory
records reach them through the session hooks. You can simply say "remember that…".

## From the CLI

```bash
graphit memory search "release process"
graphit memory search --scope user --classification convention   # no text: list with filters
graphit memory get <id> --history

graphit memory save --title "Release from main only" --classification decision \
  --body "Tags are cut from main after CI is green." --tag release --mandatory
graphit memory save --id <id> --important            # change one field, keep the rest
graphit memory save --id <id> --body-file notes.md
graphit memory delete <id>
```

`save` without `--id` creates a record; with `--id` it changes only the fields you pass. It prints
`{id, revision}`. Search modes are `fts` (default), `semantic` and `hybrid`;
`graphit memory index [--refresh]` rebuilds the search index if needed, and the Answers index too
when the Answer module is enabled (reported under `answers`).

## In the web UI

**Memory** shows project and personal memories (switch with *This project* / *Personal*): search,
filter by kind, tag, *Mandatory* or *Important*, read a memory with who wrote it and how it changed,
and create, edit or delete one (deleting asks first and says what agents lose).

## Dream (optional)

Dream is an opt-in background job that consolidates memory while you are idle. See
[AI models](ai-models.md#dream).
