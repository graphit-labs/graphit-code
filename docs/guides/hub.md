---
title: "Hub"
description: "Publish and install skills, agents, rules, commands, MCP servers, language profiles and indexed code or documentation."
---

# Hub

The Hub is a versioned catalog of things worth reusing across projects, machines and teams.

| Type | What it is |
|---|---|
| `skill`, `agent`, `rule`, `command`, `workflow`, `power` | agent instructions and profiles, written into each agent's own folders |
| `mcp` | an MCP server definition, added to the agent's MCP configuration |
| `language` | an AST language profile |
| `ast`, `knowledge` | an indexed codebase or documentation set, queryable without the source |

Every artifact has a **producer** (the ID of the project that publishes it), an **id** and a
**version**. Installs record the exact version, so `graphit hub sync` reproduces the same files on
another machine. Publishing and remote installs need a provider with shared storage (S3 or a
Graphit Broker, see [Remote sharing](remote-sharing.md)); installing from a local folder does not.

## Find and install

```bash
graphit hub search --remote --provider company                       # producers on a provider
graphit hub search --remote --provider company --producer <project-id> --type skill
graphit hub install --provider company --producer <project-id> --type skill --id review-checklist
graphit hub install --provider company --producer <project-id> --type agent --id reviewer --version 2

# from a local folder
graphit hub install-local --source-dir /abs/path/to/skill --producer <project-id> \
  --kind skill --id review-checklist --version 1
```

`--version` defaults to `latest`. Files are written in the format of your agent.

## Manage installed artifacts

```bash
graphit hub search                                  # what this project has installed
graphit hub read --type skill --id review-checklist                 # its manifest
graphit hub read --type skill --id review-checklist --path SKILL.md # one of its files
graphit hub update --provider company --producer <project-id> --type skill --id review-checklist
graphit hub remove --type skill --id review-checklist
graphit hub sync                                    # reinstall exactly the recorded versions
graphit hub forget --kind skill --id review-checklist   # drop the record, keep the files
```

If you edited an installed file, update and sync report a conflict instead of overwriting it.

## Publish

```bash
graphit hub publish --provider company --kind skill --id review-checklist \
  --version 1.2.0 --name "Review checklist" --description "PR review steps" --set-latest
graphit hub unpublish --provider company --producer <project-id> --kind skill \
  --id review-checklist --version 1.2.0
```

`--dependency <kind> <id> <version>` (repeatable) declares dependencies on other artifacts.
Unpublishing removes the catalog entry; existing installations keep working.

## Share indexed code and documentation

Publish this project's code graph and wiki so other projects and their agents can query them:

```bash
graphit hub publish-native --provider company --kind ast \
  --id payments-code --version 2026.11.1 --name "Payments code"
graphit hub publish-native --provider company --kind knowledge \
  --id payments-docs --version 2026.11.1 --name "Payments docs"
```

Install and query them elsewhere:

```bash
graphit hub install-native --provider company --producer <project-id> --kind ast \
  --id payments-code --version 2026.11.1
graphit ast search "refund" --project payments-code@2026.11.1
graphit knowledge search "refund" --project payments-docs@2026.11.1
```

Installed contexts are read directly from storage. You can also move indexed data by file with
`graphit ast export`, `graphit knowledge export` and `graphit package install`.

A CI job on a self-hosted runner with a logged-in Graphit installation can publish on every
release with `graphit --non-interactive hub publish-native … --project-dir .`.

## Agents

Agents see three Hub tools: `graphit_hub_search`, `graphit_hub_read` and `graphit_hub_install`
(`action: install | update | remove`). Publishing stays in the CLI.

## In the web UI

With a Broker account, **Hub** has two tabs. **Installed** lists the skills, commands, agents and
rules installed for the current project (update or remove each) and the code indexes, docs and
languages installed on this machine. **Catalogue** lists publishers; pick one to see what it shares
and install an artifact for one of your agents. Code indexes and docs install with
`graphit hub install-native`, and publishing stays in the CLI.
