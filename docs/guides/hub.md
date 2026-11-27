---
title: "Hub"
description: "Publish and install skills, agents, rules, commands, MCP servers, language profiles and indexed code or documentation."
---

# Hub

The Hub is a versioned catalog for things worth reusing across projects, machines and teams.

| Kind | What it is |
|---|---|
| `skill`, `agent`, `rule`, `command`, `workflow`, `power` | agent instructions and profiles, installed into each agent's native folders |
| `mcp` | an MCP server definition, added to the agent's MCP configuration |
| `language` | an AST language profile |
| `ast`, `knowledge` | an indexed codebase or documentation set, queryable without cloning the source |

Every artifact has a **producer** (the ID of the project that publishes it), an **id** and a
**version**. Installs record the exact version, so `graphit sync` reproduces the same files on
another machine.

Publishing and remote installs need a provider with shared storage — S3 or a Graphit Broker. See
[Remote sharing](remote-sharing.md). Local installs from a directory work without one.

## Install

```bash
# Find what a remote project publishes
graphit hub projects --provider company
graphit hub search --provider company --producer <project-id>

# Install into this project (or --global for all projects)
graphit hub install --provider company --producer <project-id> --kind skill --id review-checklist
graphit hub install --provider company --producer <project-id> --kind agent --id reviewer --version 2

# Install from a local folder
graphit hub install-local --source-dir /abs/path/to/skill --producer <project-id> \
  --kind skill --id review-checklist --version 1
```

`--version` defaults to `latest`. Installed files are written in the format of your agent
(`--agent` to choose another). Remote commands go through a Broker by default; with a plain S3
provider add `--transport standalone`.

## Manage installed artifacts

```bash
graphit hub list                    # this project
graphit hub list --global
graphit hub update                  # move to newer remote versions (explicit)
graphit hub sync                    # reinstall exactly the recorded versions
graphit hub remove --kind skill --id review-checklist
```

If you edited an installed file, update and sync report a conflict instead of overwriting your
change.

## Publish

```bash
graphit hub authored list                      # artifacts authored in this project
graphit hub publish --provider company --kind skill --id review-checklist \
  --version 1.2.0 --name "Review checklist" --description "PR review steps" --set-latest
graphit hub unpublish --provider company --producer <project-id> --kind skill --id review-checklist --version 1.2.0
```

Artifacts can declare dependencies on other artifacts with `--dependency <kind> <id> <version>`
(repeatable).
Unpublishing removes the catalog entry; existing installations keep working.

## Share indexed code and documentation

Publish the current project's code graph and wiki so other projects (and their agents) can query
them:

```bash
graphit hub publish-native --provider company --kind ast \
  --id payments-code --version 2026.11.1 --name "Payments code"
graphit hub publish-native --provider company --kind knowledge \
  --id payments-docs --version 2026.11.1 --name "Payments docs"
```

Install and query them elsewhere:

```bash
graphit hub install-native --provider company --producer <project-id> --kind ast --id payments-code --version 2026.11.1
graphit ast imports
graphit ast search "refund" --context payments-code@2026.11.1
graphit knowledge search "refund" --artifact-id payments-docs --artifact-version 2026.11.1
```

Installed contexts read data directly from storage; no repository clone is needed. You can also
move indexed data by file with `graphit ast export`, `graphit knowledge export` and
`graphit package install`.

### From CI

A CI job can publish on every release from a runner that already has a logged-in Graphit
installation and an indexed checkout:

```yaml
- run: |
    graphit --non-interactive hub publish-native --kind ast --provider "$HUB_PROVIDER" \
      --project-dir . --id "$AST_ID" --version "$GITHUB_SHA" --name "Project code"
    graphit --non-interactive hub publish-native --kind knowledge --provider "$HUB_PROVIDER" \
      --project-dir . --id "$DOCS_ID" --version "$GITHUB_SHA" --name "Project docs"
```

Login is interactive (browser or device code), so use a self-hosted runner with a persistent
installation (`GRAPHIT_GLOBAL_DIR`) rather than a fresh runner.

## In the web UI

**Hub registry** browses remote catalogs, **Installed libraries** shows what is installed,
**Project artifacts** lists what this project authors, **Publish artifacts** publishes them, and
**Code contexts** / **Knowledge contexts** list installed indexed contexts.
