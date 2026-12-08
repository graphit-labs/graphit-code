---
title: "Hub"
description: "Publish and install skills, agents, rules, commands, MCP servers, Git hooks, language profiles and indexed code or documentation."
---

# Hub

The Hub is a versioned catalog of things worth reusing across projects, machines and teams.

| Type | What it is |
|---|---|
| `skill`, `agent`, `rule`, `command`, `workflow` | agent instructions and profiles, written into each agent's own folders |
| `power` | a set of other artifacts and versions, installed together for any agent (see [Powers](#powers)) |
| `mcp` | an MCP server: a Python server run through uv, or a definition added to the agent's MCP configuration (see [MCP server artifacts](#mcp-server-artifacts)) |
| `hook` | one Git hook, a shell script or instructions the default agent checks, run by every checkout of the project (see [Hook artifacts](#hook-artifacts)) |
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

### Why an installed artifact stays

Each installation records why it is there, its **owners**: `direct` (you installed or updated
it), `broker` (the Broker requires it, see [Required artifacts](#required-artifacts)) and
`power:<producer>/<id>` for each installed power that lists it (see [Powers](#powers)). An
artifact goes only when nothing still needs it:

- `remove` or `forget` of an artifact the Broker requires is refused (`required_by_broker`); of
  an artifact an installed power lists, it is refused too (`required_by_power`, naming the power),
  from the CLI, MCP and the web UI alike, even when you also installed it yourself. Remove the
  power, or update it to a version without that artifact, first.
- Removing a power, or updating it to a version that drops a member, removes only the members
  nothing else needs: a member you installed directly, one the Broker requires or one another
  installed power lists stays (the same artifact may belong to several powers).
- When the Broker stops requiring an artifact, sync stops protecting it but never removes it;
  you can remove it yourself.

`graphit hub search` and **Installed** in the UI show each installation's owners.

## Hook artifacts

A `hook` artifact is one Git hook file named `<name>.<event>.sh` or `<name>.<event>.md`, where
`<event>` is a Git hook such as `pre-commit` or `pre-push`:

- `.sh`: a shell script, run with `bash` (`lint.pre-commit.sh`);
- `.md`: instructions your [default agent](configuration.md) checks the change against
  (`review.pre-commit.md`, for example "refuse a commit that adds a secret or an unreviewed
  migration").

The artifact ID ends in that file name (`team/lint.pre-commit.sh`); publishing or installing any
other name (no known event, no `.sh`/`.md`) fails with the expected form. Share it like the other
file kinds: in the web UI, **Hub → Share** uploads a `.zip` holding that one file and publishes it
(see [In the web UI](#in-the-web-ui)).

```bash
graphit hub install --provider company --producer <project-id> --type hook --id team/lint.pre-commit.sh
graphit hub install --provider company --producer <project-id> --type hook --id team/review.pre-commit.md
```

Hooks belong to the project, not to an agent, so `--agent` does not matter for them. Installing:

- writes the file to `.graphit/hooks/<name>.<event>.sh|md` (a `.sh` script executable);
- appends its command under `<event>` in the project's `githooks` (`.graphit/project.json`), after
  any commands already there, and registers the Git hook (see
  [Git hooks](configuration.md#git-hooks)): `bash ./.graphit/hooks/<name>.<event>.sh` for a script,
  `graphit hook run <name>.<event>.md "$@"` for an agent hook.

Update and sync replace the file in place and keep that one entry; a file you edited is a
conflict, never overwritten. `remove` deletes the file and exactly that entry (the event, and
`githooks` itself, go when they become empty); commands you wrote stay. `forget` leaves both the
file and the entry to you. Events that run one command (`proc-receive`, `fsmonitor-watchman`)
refuse a hook when the event already has a command, and take no `.md` hook (they speak a protocol
with Git).

A project `githooks` replaces the global one as a whole, so once a hook is installed the global
commands no longer run in that project; copy the ones you still want into `.graphit/project.json`.

### Agent hooks (`.md`)

`graphit hook run <name>.<event>.md [git arguments…]` is what an agent hook's `githooks` entry
runs. It takes the hook's file name, never a path, and runs only a regular file directly in this
project's `.graphit/hooks/` folder whose name ends in `.<event>.md` (links are refused), whether
the Hub installed it or you wrote it. It sends your default agent (the global `agent`, OpenCode
when none is set; `ai.cli` names another executable for it), headless and read-only:

1. a wrapper instruction, the template `features/git-hook.md`, which you can override like the
   other agent instructions (`.graphit/rules/features/git-hook.md` in the project,
   `~/.graphit/rules/features/git-hook.md` for the machine, or the Broker's instructions);
2. the hook's text;
3. what Git gave the hook: the event, its arguments and standard input, the repository root and
   the change it is about (the staged diff for `pre-commit`, `prepare-commit-msg` and
   `commit-msg`, with the commit message for the last two; the pushed commits for `pre-push`),
   cut at a fixed size.

The agent must end its answer with exactly one line
`GRAPHIT_HOOK_RESULT: {"status":"pass"|"fail","reason":"…"}`. The command exits 0 only for a
valid `pass`; a `fail`, a missing or malformed result line, an agent error, an unavailable agent
and a run longer than `hooks.agent_timeout_seconds` (default 300) all exit non-zero with the
reason on stderr, so Git stops. An agent hook never starts inside another agent hook's run.

### Hooks written in the project

A hook does not have to come from the Hub: put a file `.graphit/hooks/<name>.<event>.sh|md` in
the project and add its command to `githooks` in `.graphit/project.json` yourself (the same
command an install adds). Hook files there that the Hub did not install are listed under **Hub →
Share** with the project's resources, ready to publish, and `graphit hub publish --kind hook --id
<id ending in the file name> --version …` publishes that one file when the project has no
`.graphit/artifacts` resource for the id.

## Powers

A `power` is a set of other artifacts, each at a version, that installs together for any agent:
a team's review skill, its reviewer agent and the lint and review hooks, say. Its payload is one
file, `POWER.json`:

```json
{"v": 1, "artifacts": [
  {"artifact_type": "skill", "id": "team/review", "version": "latest", "exact": false},
  {"artifact_type": "agent", "id": "team/reviewer", "version": "2", "exact": false},
  {"producer": "<project-id>", "artifact_type": "hook", "id": "team/lint.pre-commit.sh",
   "version": "1.4.0", "exact": true}
]}
```

Each member names its `artifact_type`, `id` and `version`: `latest`, a release line `MAJOR` or
`MAJOR.MINOR`, or an exact version with `"exact": true`. `producer` defaults to the power's own
producer. A power lists `skill`, `command`, `workflow`, `agent`, `rule` and `hook` artifacts, at
most 256, each once; it cannot list another power, an MCP server, or code indexes, docs and
languages (those install per machine with `hub install-native`). The manifest is checked strictly
when the power is published and when it is installed.

```bash
graphit hub install --provider company --producer <project-id> --type power --id team/review-kit
```

Installing a power installs each member from the same provider through the ordinary install, for
the agent you install it for, and records the power among the member's owners. `hub update`
re-reads the power's latest manifest: new members are installed, the others updated to what it
lists, and the members it no longer lists are removed unless something else still needs them
(see [Why an installed artifact stays](#why-an-installed-artifact-stays)). `hub sync`, and so
`graphit init` and `graphit sync` in a checkout, reinstall the recorded exact versions of the
power and its members, as for any artifact; a power the Broker requires is updated by sync like
the other [required artifacts](#required-artifacts), its members with it. `remove` removes
the power and the members only it needed; `forget` drops the records and keeps the files.
Conflicts are those of the members' own kinds. A power installs from a provider only: publish it
first (from a `.graphit/artifacts` resource or a `.zip` in **Hub → Share**). The Broker's required
artifacts may name a power.

## MCP server artifacts

An `mcp` artifact can carry the server itself: one Python file run through
[uv](https://docs.astral.sh/uv/). Graphit needs `uv` on PATH to publish, install and run one; if it
is missing, the command fails before writing anything and says how to install it (code
`uv_missing`).

### Writing a server artifact

A server lives in `.graphit/mcp/<name>/`, which holds exactly two files:

- `server.py`: the server, with a [PEP 723](https://peps.python.org/pep-0723/) block that
  declares its Python and dependencies, and a module docstring whose first paragraph becomes the
  artifact's description;
- `server.py.lock`: its lock, written by `uv lock --script server.py`.

The folder name is the server's name (letters, digits, `_`, `-` and `.`, starting with a letter
or digit). Nothing else may be in the folder: no other file, subfolder or executable file.

```python
# /// script
# requires-python = ">=3.10"
# dependencies = ["mcp>=2.3"]
# ///
"""Look up orders by id."""
from mcp.server.mcpserver import MCPServer

app = MCPServer("orders")


@app.tool()
def order_status(order_id: str) -> str:
    """The status of one order."""
    return f"order {order_id}: shipped"


if __name__ == "__main__":
    app.run()
```

```bash
cd .graphit/mcp/orders
uv lock --script server.py                     # write or refresh server.py.lock
uv run --script --frozen server.py             # try it (speaks MCP over stdio)
graphit mcp add orders                         # register it with this project's agents
```

Agents start it with `graphit mcp run orders`: that command, with no other argument and no
environment, is what marks an agent's MCP entry as a server artifact. `graphit mcp add <name>`
writes it into the MCP configuration of every agent `graphit init` configured in the project and
of the default agent (`.mcp.json`, `.codex/config.toml`, `opencode.json` and so on); agents
without a project MCP file are listed as `unsupported`. `graphit mcp run` starts the project's
folder, else the one installed for the whole machine, with
`uv run --script --frozen --no-build --offline server.py`; stdin, stdout, stderr and the agent's
environment pass through unchanged, and Graphit adds no credentials. If the script's environment
is missing it is first created with `uv sync --script server.py --locked --no-build`.

### Publishing

```bash
graphit hub publish --provider company --kind mcp --id team/orders --version 1.0.0 --name Orders
```

The server's name is the id's last segment. An agent entry decides what is published:

- an entry running `graphit mcp run <name>` publishes the folder `.graphit/mcp/<name>/`;
- any other entry with that name is a config-only MCP server, published as before from its
  `.graphit/artifacts/mcp/<id>` resource;
- a folder no agent runs is refused (run `graphit mcp add <name>` first), and so are entries for
  the same name that differ between agents, or a run entry with extra arguments or environment.

Before publishing a server, Graphit checks that the folder holds only the two files, that
`server.py` has its PEP 723 block and a docstring, that `uv lock --script server.py --check`
passes, and that, after `uv sync --script server.py --locked --no-build`, the server started with
`uv run --script --frozen --no-build` answers MCP `initialize` and `tools/list` with at least one
tool within a minute. The two files are what the artifact carries.

### Install, update and remove

```bash
graphit hub install --provider company --producer <project-id> --type mcp --id team/orders
```

- **Install** copies the two files to a staging folder next to `.graphit/mcp/<name>` and runs the
  mandatory `uv sync --script server.py --locked --no-build` there; only if it succeeds does the
  folder take its place and the agents get their `graphit mcp run <name>` entries. When the sync
  fails, nothing is written: no folder, no entries, no record. `--alias` names the folder and the
  entries.
- **Update** stages and syncs the new release the same way and swaps the folder only when that
  sync succeeds; otherwise the installed release stays. A folder you edited is a conflict and is
  left alone.
- **Remove** deletes the folder and exactly the entries the install wrote; an entry you changed
  stays.
- **Sync** (`graphit hub sync`, and so `graphit init` and `graphit sync`) reinstalls the recorded
  versions, sync included.

`hub install --global` puts the folder in Graphit's installation directory
(`~/.graphit/mcp/<name>`) for every project on the machine; run `graphit mcp add <name>` in a
project to register it with that project's agents. A config-only MCP artifact cannot be
installed.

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
without required artifacts requires nothing. When an artifact is no longer required, sync stops
protecting it and leaves it installed; a required power protects its members the same way while
it is installed.

## Publish

```bash
graphit hub publish --provider company --kind skill --id review-checklist \
  --version 1.2.0 --name "Review checklist" --description "PR review steps" --set-latest
graphit hub unpublish --provider company --producer <project-id> --kind skill \
  --id review-checklist --version 1.2.0
```

`--dependency <kind> <id> <version>` (repeatable) declares dependencies on other artifacts.
Unpublishing removes the catalog entry; existing installations keep working.

Every command that takes `--provider` refuses a name that is not a configured provider with
`unknown_provider`, naming the providers that are (`graphit provider list`).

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
- **Installed** lists the skills, commands, agents, rules, hooks and powers installed for this
  project (or in this machine's Hub cache), with why each stays (installed by you, required by the
  Broker, part of a power), *Update*, *Update all* (per agent), a look at their files, *Remove* and
  *Forget* (Graphit stops tracking them; the files stay). A power shows its members. Below are the code indexes, docs and
  languages installed on this machine; open a code index or docs set to read it.
- **Share** lists what this project publishes, the resources it keeps under `.graphit/artifacts`
  (look at their files, publish a version, or install one for an agent without publishing), the
  hook files written in `.graphit/hooks` (publish them), and a guided upload of a ready package: a
  `.zip` for FILE kinds (a hook's one `<name>.<event>.sh|md` file, a power's `POWER.json`), or an
  exported `.ast` / `.knowledge` file.

![Hub Find: code indexes and docs published per branch, with a function read in place from the Broker](../site/assets/code-hub.jpg)

Publishing and unpublishing from the web act with the daemon's authority, so the daemon's owner
must name the account a Hub administrator: an entry `{provider, issuer, subject, scopes:
["project"]}` under `web_hub_administrators` in the daemon's `auth.json` (restart the daemon after
editing it). Without it the UI says so, and `graphit hub publish` still works.
