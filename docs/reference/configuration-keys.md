---
title: "Configuration keys"
description: "Settings and their defaults."
---

# Configuration keys

How to set these and which layer wins: [Configuration](../guides/configuration.md). Environment
names are `GRAPHIT_` + upper-case key with `.` → `__` (for example `GRAPHIT_MCP__PORT`).

Credentials and model-service endpoints are not keys; they belong to providers and accounts
(`graphit provider`, `graphit login`).

## General

| Key | Default | Meaning |
|---|---|---|
| `agent` | `opencode` | Your default agent: `init`/`sync` without `--agent` and the headless runs (Live search, Dream, roles) use it; `init` sets it globally when it is not set; global only (`config set`/`unset` write it to the installation even without `--global`); `config set`/`unset` restarts a running daemon, and a daemon started with another agent restarts on the next `init`, `mcp` or `ui` |
| `ai.cli` | the default agent's executable | Another executable for the default agent, used by Live search, Dream and agent hooks (global only, written to the installation even without `--global`; `config set`/`unset` restarts a running daemon) |
| `mcp.host` | `127.0.0.1` | Daemon listener address: MCP, the CLI's control routes and, without `ui.port`, the web UI |
| `mcp.port` | `0` (random free port) | Daemon listener port |
| `ui.port` | unset (the UI shares `mcp.port`) | Gives the web UI its own listener on this port (`0`: a random free port); the MCP port then serves only MCP, the CLI and agents. Must differ from `mcp.port`. The container image sets `8080` |
| `ui.host` | `mcp.host` | Address of the web UI's own listener (with `ui.port`) |
| `search.rerank` | `false` | Rerank AST and Knowledge search results |
| `models.idle_timeout_seconds` | `300` | Unload idle local models after this many seconds (global) |
| `models.auto_download` | `true` (`false` in development builds) | While the local provider is active, the daemon downloads its models in the background (global; restart the daemon) |
| `daemon.models` | — | Selected local models; set by the automatic download and `graphit models install/select`. An empty `{"slots":[]}` means no local models, and nothing is downloaded |
| `githooks` | — | Git event → list of commands ([Git hooks](../guides/configuration.md#git-hooks)); top-level field, not under `settings`. Installed Hub hooks add `bash ./.graphit/hooks/<name>.<event>.sh` or `graphit hook run <name>.<event>.md "$@"`; a project value replaces the global one |
| `hooks.agent_timeout_seconds` | `300` | How long the default agent may take on one `.md` Git hook (`graphit hook run`) before the hook fails |
| `unit.id`, `client.secret` | generated | Installation identity and event salt (global only) |

## Broker

| Key | Default | Meaning |
|---|---|---|
| `broker.allow_loopback_http` | `false` | Allow `http://` to a loopback Broker (development) |
| `broker.presence` | `true` | Publish this installation's inventory and Now presence to the active Broker; indexing job daemons set `false` |

## Modules

All booleans. `modules.ast`, `modules.knowledge`, `modules.memory`, `modules.task`,
`modules.hub`, `modules.answer`, `modules.embedding`, `modules.hooks` default to `true`;
`modules.dream` defaults to `false`. `modules.answer` serves [Answers](../guides/answers.md): the
Answer tools, CLI and routes, and keeping completed Live turns. See
[Configuration](../guides/configuration.md#modules).

## Knowledge

| Key | Default | Meaning |
|---|---|---|
| `knowledge.docs_dir` | `docs` | Documentation folder, relative to the project root |
| `knowledge.include_readme` | `true` | Index the root README |
| `knowledge.extensions` | `md,markdown,mdx,txt,adoc,rst,puml,plantuml,yaml,yml,json,proto,graphql,gql,wsdl,xml` | Compiled file types (comma-separated) |

## AST

| Key | Default | Meaning |
|---|---|---|
| `ast.grammar` | empty | `extension=grammar` pairs, e.g. `.sql=antlr-postgresql` |
| `ast.grammars_whitelist` | empty | Only these grammars (comma-separated) |
| `ast.grammars_blacklist` | empty | Never these grammars; wins over the whitelist |
| `ast.scip.enabled` | `true` | `false` turns SCIP off: no local command and no Docker run |
| `ast.scip.<family>.command` | empty | Absolute path of a local SCIP command for one family (`go`, `typescript`, `python`, `java`, `clang`, `dotnet`, `rust`, `ruby`, `dart`, `php`), run instead of that family's image, without Docker or privileges: the graphit-scip entrypoint, `/usr/local/bin/graphit-scip-index` in an image derived from `graphit-scip-<family>` ([SCIP without Docker](../guides/indexing-workers.md#scip-without-docker)). Global, environment or command line only, never a project. Environment: `GRAPHIT_AST__SCIP__GO__COMMAND`, `GRAPHIT_AST__SCIP__TYPESCRIPT__COMMAND`, … |
| `ast.scip.image_repository` | `ghcr.io/graphit-labs/graphit-scip` | Where the Graphit SCIP images come from: `<repository>-<family>:<ast.scip.version>`, for a registry mirror |
| `ast.scip.parsers` | empty | `extension=docker-image` pairs for custom compiler indexers |
| `ast.scip.version` | `v1` | Tag of the maintained Graphit indexer images |
| `ast.queries_dir` | `.graphit/ast/queries` | Project folder for language profile overrides |
| `ast.index_docs` | `false` | Also run the documentation folder through code indexing |
| `ast.index_source` | `true` | Store file source for exact reads |
| `ast.query.threads` | `2` | Graph query threads |
| `ast.query.buffer_pool_bytes` | `0` (engine default, up to ~80% of RAM) | Maximum graph engine buffer pool; set a byte value (≥ 4096) to cap it |

`GRAPHIT_AST_SCIP_PULL_POLICY` (environment only): `always` (default), `missing`, `never`.

## Browser

`task.browser` (global, environment or command line) tunes Broker sign-in for the web UI. People
sign in through the installation's Broker provider, and the Broker's project-access route decides
their projects; with no Broker configured there is no web sign-in and the key is ignored. Without
the key, the defaults below apply (with `allow_loopback_http: true`); set it for a public server.

| Field | Default | Meaning |
|---|---|---|
| `public_origin` | the local listener | Public HTTPS origin of the UI |
| `allow_loopback_http` | `false` | Allow plain HTTP on localhost (development) |
| `live_search` | `false` | Let web users run Live search: grants them Knowledge reads, their Live history and their Answers, where each completed turn is kept, plus sharing Answers into projects the Broker lets them write (needs the provider's MCP resource) |
| `login_timeout_ms` | `300000` | Time allowed to finish sign-in |
| `session_lifetime_ms` | `3600000` | Browser session lifetime |
| `refresh_margin_ms` | `60000` | Token refresh margin |

```bash
graphit config --global set task.browser '{"public_origin":"https://graphit.example.com"}'
```

## Dream

| Key | Default | Meaning |
|---|---|---|
| `dream.enabled` | `false` | Turn Dream on (also needs `modules.dream=true`) |
| `dream.program` | the default agent's executable | Another executable for the default agent |
| `dream.model` | the agent's default | A model the default agent lists |
| `dream.agent` | — | Hub agent artifact ID used for Dream, installed for the default agent (required when enabled) |
| `dream.agent_version` | latest | Version of that agent artifact |
| `dream.idle_timeout` | `7200` | Seconds of inactivity before Dream runs |
| `dream.max_duration` | `600` | Maximum run time in seconds |
| `dream.retries` | `2` | Retries after a failure |
| `dream.backoff` | `30` | Seconds between retries |

## Agent instructions

`agents.<agent>.instructions` (hyphens become underscores, e.g. `agents.kiro_v3.instructions`) stores
the choices made with `roles`/`skills` options so later syncs reuse them. Edit it through those
commands, not by hand.

## Indexing

A daemon runs Broker indexing jobs only when `indexing.run_jobs` is `true` and the
installation's one provider is a Broker signed in with a service credential
(`graphit login --service-credential-file`) whose identity holds `indexing:work`; otherwise none
of these keys is read. See
[Repository indexing workers](../guides/indexing-workers.md). Paths that are not absolute are
relative to the installation directory.

| Key | Default | Meaning |
|---|---|---|
| `daemon.mode` | `daemon` | `worker`: run only indexing jobs, with no listener, UI or MCP (same as `graphit daemon --worker`) |
| `indexing.run_jobs` | `true` in worker mode, otherwise `false` | `true` lets a normal daemon signed in with a service credential run jobs beside its projects |
| `indexing.work_dir` | `<installation>/indexing` | Clone cache and job directories |
| `indexing.concurrency` | `1` | Jobs run at once (1–16) |
| `indexing.job_timeout` | `1h` | Local limit per job; the Broker's deadline also applies |
| `indexing.allowed_hosts` | `[]` | Extra allowlist of Git hosts, also sent to the Broker so it leases only their repositories; empty trusts the Broker's validation and takes every repository |
| `indexing.ssh.key_file` | — | The SSH key; empty uses OpenSSH's defaults and `~/.ssh/config` |
| `indexing.ssh.known_hosts_file` | `~/.ssh/known_hosts` | Host keys, checked strictly |
| `indexing.ssh.config_file` | `~/.ssh/config` if present | An ssh config for per-host keys |
| `indexing.ssh.connect_timeout` | `15s` | |
| `indexing.cache.max_bytes` | `20GiB` | Clone cache size before least-recently-used clones are removed |
| `indexing.cache.max_repositories` | `200` | Clones kept |
| `indexing.cache.fetch_timeout` | `10m` | Per fetch |
| `indexing.cache.max_fetch_bytes` | `8GiB` | Most a single fetch may grow a clone |
| `indexing.https.token_file` | — | A token for HTTPS remotes (one line, readable only by the worker); sent as HTTP Basic credentials, only to `indexing.https.hosts` |
| `indexing.https.username` | `x-access-token` | The user name sent with the token (GitLab accepts any, such as `oauth2`; Bitbucket Cloud wants `x-token-auth`) |
| `indexing.https.hosts` | `indexing.allowed_hosts` | `host` or `host:port` entries the token is sent to; required with a token when `allowed_hosts` is empty |
| `indexing.https.ca_file` | — | Extra CA certificates for HTTPS remotes (`http.sslCAInfo`) |

Durations take `s`, `m` or `h`; sizes take `KiB`, `MiB`, `GiB` or plain bytes.

## Advanced limits

`hub.limits.*` and `data.local_graph` hold input-size limits for Hub operations and graph files.
The defaults suit normal use; change them only if an operation reports a limit error.
