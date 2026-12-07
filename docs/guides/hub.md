---
title: "Hub"
description: "Publish and install skills, agents, rules, commands, MCP servers, Git hooks, language profiles and indexed code or documentation."
---

# Hub

The Hub is a versioned catalog of things worth reusing across projects, machines and teams.

| Type | What it is |
|---|---|
| `skill`, `agent`, `rule`, `command`, `workflow`, `power` | agent instructions and profiles, written into each agent's own folders |
| `mcp` | an MCP server definition, added to the agent's MCP configuration |
| `hook` | one Git hook script, run by every checkout of the project (see [Hook artifacts](#hook-artifacts)) |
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
An artifact the Broker requires cannot be removed or forgotten (see
[Required artifacts](#required-artifacts)).

## Hook artifacts

A `hook` artifact is one Git hook script named `<name>.<event>`, where `<event>` is a Git hook such
as `pre-commit` or `pre-push`: `lint.pre-commit`, `checks.pre-push`. The artifact ID ends in that
name (`team/lint.pre-commit`); publishing or installing a name without a known event fails.
Share it like the other file kinds: in the web UI, **Hub → Share** uploads a `.zip` holding that
one file and publishes it (see [In the web UI](#in-the-web-ui)).

```bash
graphit hub install --provider company --producer <project-id> --type hook --id team/lint.pre-commit
```

Hooks belong to the project, not to an agent, so `--agent` does not matter for them. Installing:

- writes the script to `.graphit/hooks/<name>.<event>`, executable;
- appends `bash ./.graphit/hooks/<name>.<event>` under `<event>` in the project's `githooks`
  (`.graphit/project.json`), after any commands already there, and registers the Git hook (see
  [Git hooks](configuration.md#git-hooks)).

Update and sync replace the script in place and keep that one entry; a script you edited is a
conflict, never overwritten. `remove` deletes the script and exactly that entry (the event, and
`githooks` itself, go when they become empty); commands you wrote stay. `forget` leaves both the
script and the entry to you. Events that run one command (`proc-receive`, `fsmonitor-watchman`)
refuse a hook when the event already has a command.

A project `githooks` replaces the global one as a whole, so once a hook is installed the global
commands no longer run in that project; copy the ones you still want into `.graphit/project.json`.

## Required artifacts

A Broker administrator can require artifacts in every project. `graphit sync` (and `graphit init`,
which runs it) fetches that list from the active Broker right after its agent instructions and,
before the other Hub updates, installs each required artifact from that Broker that is missing and
updates the others the way `graphit hub update` does, for the project's agents: to the latest
version, or to the newest release of a required line such as `2` or `2.1`. A required exact
version that is already installed is kept without asking the Broker. The sync result lists each one as `installed`, `updated`, `kept` or `failed`; one
failure does not stop the others, but sync then fails.

The last list is kept in `~/.graphit/broker-required-artifacts.json` and used while the Broker is
unreachable. A required artifact installed from that Broker cannot be removed or forgotten
(`required_by_broker`); a copy from somewhere else can, so sync can install the Broker's. A Broker
without required artifacts requires nothing.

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

With a Broker account the UI first asks you to sign in, then **Hub** has three tabs. The provider is
your account's; you never type a provider or a producer ID.

- **Find** searches everything shared on the Broker, across publishers, by name, description, tag or
  publisher, and filters by kind or publisher. Open a result to see its versions and description.
  - A **code index** or **docs set** opens a reader: search its symbols and read their source, or
    browse and search its pages and follow links between them. The reads go straight to the Broker's
    storage, so nothing is installed or downloaded. To give your agents that context in every
    project, copy the `graphit hub install-native` command shown under the reader.
  - Any other kind shows its files (type another path to read more) and installs for one of your
    agents, at the version you pick; once installed it offers *Update to* the latest version.
  - An artifact this project publishes can be unpublished: one version or all of them. Unpublishing
    takes it out of the catalogue; projects that installed it keep working and its packages stay in
    storage. Unpublishing the latest version leaves the artifact without a latest version until you
    publish again.
- **Installed** lists the skills, commands, agents and rules installed for this project (or in this
  machine's Hub cache), with *Update*, *Update all* (per agent), a look at their files, *Remove* and
  *Forget* (Graphit stops tracking them; the files stay). Below are the code indexes, docs and
  languages installed on this machine; open a code index or docs set to read it.
- **Share** lists what this project publishes, the resources it keeps under `.graphit/artifacts`
  (look at their files, publish a version, or install one for an agent without publishing), and a
  guided upload of a ready package: a `.zip` for FILE kinds, or an exported `.ast` / `.knowledge`
  file.

![Hub Find: code indexes and docs published per branch, with a function read in place from the Broker](../site/assets/code-hub.jpg)

Publishing and unpublishing from the web act with the daemon's authority, so the daemon's owner
must name the account a Hub administrator: an entry `{provider, issuer, subject, scopes:
["project"]}` under `web_hub_administrators` in the daemon's `auth.json` (restart the daemon after
editing it). Without it the UI says so, and `graphit hub publish` still works.
