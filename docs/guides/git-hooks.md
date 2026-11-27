---
title: "Git hooks"
description: "Run project checks on Git events and keep tasks and memory in step with commits and branches."
---

# Git hooks

Graphit uses Git's native hook configuration (Git 2.54 or newer) for two things:

1. **Your project checks** — commands you list per Git event, such as linting before a commit.
2. **Task and Memory versioning** — task and project memory state is snapshotted with each commit
   and restored when you check out another commit or branch.

`graphit init` installs both in a Git repository. These are separate from the agent context hooks
described in [Agent integration](agents-integration.md).

## Configure checks

Add `githooks` to `.graphit/project.json` (an ordered list of shell commands per event):

```json
{
  "id": "…",
  "name": "my-project",
  "githooks": {
    "pre-commit": ["git diff --cached --check", "npm run lint"],
    "pre-push": ["npm test"]
  }
}
```

Or use the CLI:

```bash
graphit config set githooks '{"pre-commit":["cargo fmt --check"],"pre-push":["cargo test"]}'
graphit config --global set githooks '{"pre-commit":["git diff --cached --check"]}'  # all projects
graphit config set githooks '{}'     # no checks for this project
graphit config unset githooks        # fall back to the global value
```

The project value replaces the global one as a whole (events are not merged). Changing commands of
an event that is already registered takes effect immediately. After adding or removing events, run:

```bash
graphit git sync
```

## How commands run

- Each command runs in its own `sh -c` from the repository root, in order. The first failure
  stops the sequence and fails the hook (so `pre-commit` can block a commit).
- Use POSIX shell syntax, even on Windows (Git for Windows provides `sh`). Avoid machine-specific
  absolute paths; call tools through `PATH` or with paths relative to the repository.
- Git's hook arguments are available as `$1`, `$2`, … and as `GRAPHIT_HOOK_NAME`,
  `GRAPHIT_HOOK_ARG_COUNT`, `GRAPHIT_HOOK_ARG_1`, …. Standard input (for example the ref list of
  `pre-push`) is passed to every command.
- Output appears live.

```json
{"githooks": {"pre-push": ["./tools/check-push \"$1\" \"$2\""]}}
```

## Install, inspect, remove

```bash
graphit git install     # snapshot current task/memory state and register hooks
graphit git sync        # re-register after event changes
graphit git remove      # remove Graphit's registrations only
git config --local --get-regexp '^hook\.graphit--'
git hook run pre-commit
```

Other tools' hooks are left alone. Graphit does not use `core.hooksPath`.

## Tasks and memory across commits

With Task or Memory enabled, Graphit also handles `post-commit`, `post-checkout`, `post-merge`,
`post-rewrite`, `post-applypatch` and `reference-transaction`:

- a commit records the current task and project memory state;
- checking out a commit or branch restores the matching state;
- a merge combines independent changes and reports conflicting edits.

User memory is never part of this. Projects without Git simply keep one current state per version.

If a post-commit step fails, the commit itself still exists. Fix the reported problem and retry:

```bash
graphit git snapshot            # bind current state to HEAD
graphit git restore [<commit>]  # restore the state for the checked-out commit
```
