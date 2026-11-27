---
title: "Configuration"
description: "Where Graphit settings live, how to change them, module switches and file selection."
---

# Configuration

Graphit has one key/value configuration system. Keys are dotted names such as
`knowledge.docs_dir` or `modules.ast`. The full list is in the
[configuration key reference](../reference/configuration-keys.md).

## Read and change settings

```bash
graphit config list                               # effective values and where each comes from
graphit config get knowledge.docs_dir
graphit config set knowledge.docs_dir documentation   # this project (.graphit/project.json)
graphit config --global set search.rerank true        # this machine (~/.graphit/config.json)
graphit config unset knowledge.docs_dir
graphit -c knowledge.docs_dir=documentation knowledge list   # one command only
```

Values are parsed as JSON when possible (`true`, `3`, `{"a":1}`), otherwise as text. List-like
settings such as `knowledge.extensions` or `ast.grammars_whitelist` are comma-separated strings:

```bash
graphit config set knowledge.extensions 'md,txt,adoc'
```

Secrets are redacted in `get`/`list` output and cannot be stored in the project file. Credentials
(API keys, S3 keys, Broker login) belong to providers and accounts, not to `config` — see
[Remote sharing](remote-sharing.md) and [AI models](ai-models.md).

## Where values come from

The first layer that has a value wins:

1. `-c key=value` on the command line;
2. environment variable;
3. project: `.graphit/project.json` (commit this file);
4. global: `~/.graphit/config.json`;
5. built-in default.

Environment names are `GRAPHIT_` + the key in upper case with dots replaced by **two**
underscores: `knowledge.docs_dir` → `GRAPHIT_KNOWLEDGE__DOCS_DIR`, `modules.task` →
`GRAPHIT_MODULES__TASK`.

`--global-dir <dir>` or `GRAPHIT_GLOBAL_DIR` moves the whole installation (default `~/.graphit`).
If you use a custom location, the agent host must see the same variable.

Some services read settings only at startup. After changing listener, browser or `ai.cli` settings,
run `graphit daemon restart`.

## The project file

`.graphit/project.json` holds the project identity, Git hook commands and project settings:

```json
{
  "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
  "name": "payments-api",
  "description": "Payment service",
  "githooks": {"pre-commit": ["git diff --cached --check"]},
  "settings": {"knowledge.docs_dir": "docs"}
}
```

- `id` is created by `graphit init`. Keep it: it ties all clones and worktrees to the same data.
  Do not copy it into a different project.
- `name` can be changed freely.
- `githooks` maps Git events to commands — see [Git hooks](git-hooks.md).
- `settings` holds ordinary keys. `graphit config set` edits it for you.

## Turn modules on or off

| Key | Default | Turns off… |
|---|---|---|
| `modules.ast` | `true` | code indexing and the code graph |
| `modules.knowledge` | `true` | documentation wiki |
| `modules.memory` | `true` | Memory |
| `modules.task` | `true` | Tasks and sessions |
| `modules.hub` | `true` | Hub artifacts |
| `modules.embedding` | `true` | background vector computation (lexical search keeps working) |
| `modules.hooks` | `true` | context delivered by agent hooks |
| `modules.dream` | `false` | Dream, background memory consolidation (opt-in, also needs `dream.enabled`) |

Disabled modules are also left out of the instructions given to agents.

```bash
graphit config --global set modules.embedding false
graphit config set modules.task false
```

## Choose which files are indexed

Code indexing reads the project tree; Knowledge reads the documentation folder.

| Setting | Default | Meaning |
|---|---|---|
| `knowledge.docs_dir` | `docs` | Documentation folder |
| `knowledge.include_readme` | `true` | Also index the root README |
| `knowledge.extensions` | `md,markdown,mdx,txt,adoc,rst,puml,plantuml,yaml,yml,json,proto,graphql,gql,wsdl,xml` | File types compiled into the wiki |
| `ast.grammars_whitelist` / `ast.grammars_blacklist` | empty | Restrict or exclude languages |

Exclude paths with ignore files, using `.gitignore` syntax:

| File | Applies to |
|---|---|
| `.gitignore` | everything |
| `.astignore` | code indexing |
| `.wikiignore` | Knowledge |

Ignore files can be nested; each applies to its own folder and below. As in Git, a negation cannot
re-include a file whose parent folder is excluded — exclude the folder's contents instead:

```gitignore
generated/*
!generated/driver.rs
```

## What lives where

In the repository (commit these):

| Path | Purpose |
|---|---|
| `.graphit/project.json` | identity, settings, Git hook commands |
| `.graphit/rules/` | project overrides for agent instructions |
| `.graphit/ast/queries/` | project language profile overrides ([AST profiles](../reference/ast-profiles.md)) |
| `.astignore`, `.wikiignore` | indexing exclusions |
| agent files (`.codex/`, `.claude/`, `.cursor/`, `.agents/`, …) | written by `graphit init`/`sync`; follow your team's policy |

In the installation (`~/.graphit`, private to you): global config, accounts, installed models,
the indexes and records of every project (`projects/<id>/…`), installed Hub artifacts, daemon state
and logs. Do not commit or edit these by hand.

## Agent selection

`agent` is the default agent integration used by `init` and `sync` (for example `claude`). `init
--agent` sets it on first use. To publish for another agent too, run `graphit init --agent <name>`
again or `graphit sync --agent <name>`.
