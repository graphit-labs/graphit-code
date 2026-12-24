---
title: "Configuration"
description: "Where Graphit settings live, how to change them, module switches, file selection and Git hooks."
---

# Configuration

Settings are dotted keys such as `knowledge.docs_dir` or `modules.ast`. All keys and defaults are
in the [configuration key reference](../reference/configuration-keys.md).

## Read and change settings

```bash
graphit config list                                   # effective values and their source
graphit config get knowledge.docs_dir
graphit config set knowledge.docs_dir documentation   # this project (.graphit/project.json)
graphit config --global set search.rerank true        # this machine (~/.graphit/config.json)
graphit config unset knowledge.docs_dir
graphit -c knowledge.docs_dir=documentation knowledge list   # one command only
```

Values are parsed as JSON when possible (`true`, `3`, `{"a":1}`), otherwise as text. List settings
such as `knowledge.extensions` are comma-separated strings. Secrets are redacted in output and
cannot be stored in the project file; credentials belong to providers and accounts (see
[Remote sharing](remote-sharing.md) and [AI models](ai-models.md)).

The first layer that has a value wins:

1. `-c key=value` on the command line;
2. environment: `GRAPHIT_` + upper-case key with `.` → `__` (`GRAPHIT_KNOWLEDGE__DOCS_DIR`);
3. project: `.graphit/project.json` (commit it);
4. global: `~/.graphit/config.json`;
5. built-in default.

`--global-dir <dir>` or `GRAPHIT_GLOBAL_DIR` moves the whole installation (default `~/.graphit`);
agent hosts must then see the same variable. Listener and browser settings are read at startup:
run `graphit daemon restart` after changing them. The daemon also reads `agent` and `ai.cli` at
startup, and `graphit config set`/`unset` of either restarts a running daemon for you.

## The project file

```json
{
  "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
  "name": "payments-api",
  "description": "Payment service",
  "githooks": {"pre-commit": ["git diff --cached --check"]},
  "settings": {"knowledge.docs_dir": "docs"}
}
```

`id` is created by `graphit init` and ties all clones and worktrees to the same data; keep it and
never copy it into another project. `name` can change freely. `settings` holds ordinary keys.

## Modules

| Key | Default | Turns off… |
|---|---|---|
| `modules.ast` | `true` | code indexing and the code graph |
| `modules.knowledge` | `true` | the documentation wiki |
| `modules.memory` | `true` | Memory |
| `modules.task` | `true` | Tasks and sessions |
| `modules.hub` | `true` | Hub artifacts |
| `modules.answer` | `true` | [Answers](answers.md): saved explanations, including every Live search answer (Broker module `answer`) |
| `modules.embedding` | `true` | background vector computation (lexical search keeps working) |
| `modules.hooks` | `true` | context delivered by agent hooks |
| `modules.dream` | `false` | Dream memory consolidation (opt-in, also needs `dream.enabled`) |

Disabled modules are also left out of agent instructions and the MCP tool list.

## Which files are indexed

| Setting | Default | Meaning |
|---|---|---|
| `knowledge.docs_dir` | `docs` | documentation folder |
| `knowledge.include_readme` | `true` | also index the root README |
| `knowledge.extensions` | `md,markdown,mdx,txt,adoc,rst,puml,plantuml,yaml,yml,json,proto,graphql,gql,wsdl,xml` | file types compiled into the wiki |
| `ast.grammars_whitelist` / `ast.grammars_blacklist` | empty | restrict or exclude languages |

Exclude paths with ignore files in `.gitignore` syntax: `.gitignore` (everything), `.astignore`
(code) and `.wikiignore` (Knowledge). They can be nested; each module joins its own file with Git's
rules, and its own file wins. Git's rules are every `.gitignore`, then the repository's
`.git/info/exclude` and your `core.excludesFile`, in Git's order. As in Git, a negation cannot
re-include a file whose parent folder is excluded; exclude the folder's contents instead
(`generated/*` then `!generated/driver.rs`). Linked worktrees inside the checkout (such as
`.claude/worktrees/`) are never indexed as part of it; submodules and nested repositories are.

## Git hooks

Graphit registers Git hooks through Git's config-based hook registry (Git 2.54 or newer) for two
jobs: running your project checks, and keeping Task and project Memory in step with commits.

**Project checks.** List commands per Git event under `githooks`:

```bash
graphit config set githooks '{"pre-commit":["cargo fmt --check"],"pre-push":["cargo test"]}'
graphit config --global set githooks '{"pre-commit":["git diff --cached --check"]}'  # all projects
graphit git sync          # after adding or removing events
```

Each command runs with `sh -c` from the repository root, in order; the first failure fails the
hook. Git's hook arguments are `$1`, `$2`, … and standard input is passed through. The project
value replaces the global one as a whole.

Installing a [Hub hook artifact](hub.md#hook-artifacts) adds its own command,
`bash ./.graphit/hooks/<name>.<event>.sh` for a script or `graphit hook run <name>.<event>.md "$@"`
for a hook the default agent checks ([agent hooks](hub.md#agent-hooks-md)), to the project's
`githooks` and registers the event; removing it takes out only that command. You can write such a
hook file in `.graphit/hooks/` yourself and add the same command. Global commands are not copied into the project, so a project with
an installed hook stops running the global ones until you add them to `.graphit/project.json`.

**Tasks and memory.** A commit records the current task, project memory and shared Answer state;
checking out a commit restores the matching state; a merge combines independent changes. Each
branch keeps its own records: switching to a branch brings back its records, including the ones it
had not committed yet. User memory and private Answers are never versioned; a commit made before
Answers were enabled leaves the shared Answers as they are.

These hooks print nothing when the records followed Git and never fail the Git command: Git cannot
undo a commit, checkout or merge from them. When the records could not follow, one line says why
and what to run, for example:

```text
graphit: records did not follow this post-checkout: commit 4f2c0d9e1a7b has no record snapshot; `graphit git snapshot` binds the current records to HEAD
```

```bash
graphit git snapshot              # bind the current state to HEAD
graphit git restore [<commit>]    # restore the state of the checked-out commit
graphit git install | sync | remove
```

## What lives where

In the repository (commit these): `.graphit/project.json`, `.graphit/hooks/` (installed Hub
hooks), `.graphit/rules/` (instruction
overrides), `.graphit/ast/queries/` ([AST profile](../reference/ast-profiles.md) overrides),
`.astignore`, `.wikiignore`, and the agent files written by `init`/`sync` (`.codex/`, `.claude/`,
`.cursor/`, `.agents/`, …) according to your team's policy.

In the installation (`~/.graphit`, private): global config, accounts, models, the indexes and
records of every project, installed Hub artifacts, daemon state, and the Claude Code plugin of a
[global install](agents-integration.md#global-install) (`agents/claude`). Do not commit or edit it
by hand.

In your user configuration, only after `graphit init --global --agent <name>`: that agent's
Graphit blocks, entries and files (`~/.codex/`, `~/.config/opencode/`, …), which `sync` keeps
current and `graphit remove --global --agent <name>` takes away.

The agent's AI credentials are the ones in the environment of the process that runs it (the
daemon's, for Live search, Dream and roles): `ANTHROPIC_API_KEY`, `CLAUDE_CODE_OAUTH_TOKEN`,
`OPENAI_API_KEY`, the agent's own sign-in and so on. On a shared server, people signed in through
a Broker can use [their own credential](remote-sharing.md#each-persons-ai-key) instead, and then
the server needs none.

`agent` is this machine's default agent: `init` and `sync` use it when `--agent` is omitted, and
Graphit runs it headless for Live search, Dream and role runs, also when an agent calls those
through MCP. It does not limit which agents a project integrates. With none configured it is
OpenCode and the daemon starts anyway; the first `init` (also `init --global`) sets it globally
to its agent, and
`graphit config --global set agent <name>` changes it.
