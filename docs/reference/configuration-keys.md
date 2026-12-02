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
| `agent` | `codex` on a fresh install | Default agent integration for `init`/`sync` |
| `ai.cli` | the default agent's executable | Another executable for the default agent, used by Live search, Ask and conversations (global only; restart the daemon) |
| `mcp.host` | `127.0.0.1` | Daemon listener address (MCP and web UI) |
| `mcp.port` | `0` (random free port) | Daemon listener port |
| `search.rerank` | `false` | Rerank AST and Knowledge search results |
| `models.idle_timeout_seconds` | `300` | Unload idle local models after this many seconds (global) |
| `daemon.models` | — | Selected local models; managed by `graphit models install/select` |
| `githooks` | — | Git event → list of commands ([Git hooks](../guides/configuration.md#git-hooks)); top-level field, not under `settings` |
| `unit.id`, `client.secret` | generated | Installation identity and event salt (global only) |

## Broker

| Key | Default | Meaning |
|---|---|---|
| `broker.allow_loopback_http` | `false` | Allow `http://` to a loopback Broker (development) |
| `broker.presence` | `true` | Publish this installation's inventory and Now presence to the active Broker; indexing job daemons set `false` |

## Modules

All booleans. `modules.ast`, `modules.knowledge`, `modules.memory`, `modules.task`,
`modules.hub`, `modules.embedding`, `modules.hooks` default to `true`; `modules.dream` defaults to
`false`. See [Configuration](../guides/configuration.md#modules).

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
| `ast.scip.enabled` | `true` | `false` turns SCIP off whether or not Docker is on `PATH` (indexing jobs set it) |
| `ast.scip.parsers` | empty | `extension=docker-image` pairs for custom compiler indexers |
| `ast.scip.version` | `v1` | Tag of the maintained Graphit indexer images |
| `ast.queries_dir` | `.graphit/ast/queries` | Project folder for language profile overrides |
| `ast.index_docs` | `false` | Also run the documentation folder through code indexing |
| `ast.index_source` | `true` | Store file source for exact reads |
| `ast.query.threads` | `2` | Graph query threads |
| `ast.query.buffer_pool_bytes` | `0` (engine default, up to ~80% of RAM) | Maximum graph engine buffer pool; set a byte value (≥ 4096) to cap it |

`GRAPHIT_AST_SCIP_PULL_POLICY` (environment only): `always` (default), `missing`, `never`.

## Browser

`task.browser` (global, environment or command line) configures Broker sign-in for the web UI. It
is derived automatically from an active Broker account; set it for a public server.

| Field | Default | Meaning |
|---|---|---|
| `providers` | — | Broker provider names allowed to sign in (required) |
| `project_endpoint` | — | Broker project-access endpoint, `https://<broker>/v1/project/access/authorize` (required) |
| `public_origin` | the local listener | Public HTTPS origin of the UI |
| `allow_loopback_http` | `false` | Allow plain HTTP on localhost (development) |
| `knowledge_conversations` | `false` | Enable Knowledge conversations in the UI (needs the provider's MCP resource) |
| `login_timeout_ms` | `300000` | Time allowed to finish sign-in |
| `session_lifetime_ms` | `3600000` | Browser session lifetime |
| `refresh_margin_ms` | `60000` | Token refresh margin |

```bash
graphit config --global set task.browser '{"providers":["company"],"project_endpoint":"https://broker.example.com/v1/project/access/authorize","public_origin":"https://graphit.example.com"}'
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

A daemon runs Broker indexing jobs only when `indexing.run_jobs` is `true` and
`indexing.worker_credential_file` is set; otherwise none of these keys is read. See
[Repository indexing workers](../guides/indexing-workers.md). Paths that are not absolute are
relative to the installation directory.

| Key | Default | Meaning |
|---|---|---|
| `daemon.mode` | `daemon` | `worker`: run only indexing jobs, with no listener, UI or MCP (same as `graphit daemon --worker`) |
| `indexing.run_jobs` | `true` | `false` on a shared server that must never run jobs |
| `indexing.broker_provider` | — (required to run jobs) | The provider in `auth.json` whose Broker endpoint the worker uses |
| `indexing.worker_credential_file` | — | File holding the worker's `gb_sc_` token (needs `indexing:work` on the Broker) |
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

Durations take `s`, `m` or `h`; sizes take `KiB`, `MiB`, `GiB` or plain bytes.

## Advanced limits

`hub.limits.*` and `data.local_graph` hold input-size limits for Hub operations and graph files.
The defaults suit normal use; change them only if an operation reports a limit error.
