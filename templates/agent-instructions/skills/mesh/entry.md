# {{ brand_display }} Mesh

The service mesh maps which systems provide and consume which interfaces and resources, across projects and versions. Nothing extracts it from the code: you keep it. Each system's `.{{ brand }}/mesh.yaml` is committed with its code, so every branch has its own mesh and each change is reviewed with the code it describes. {{ brand_display }} resolves the files of every system into consumer → provider edges and answers impact and outage questions over them. Code details stay in AST: the mesh says which systems are involved, and each entry's evidence (`path:line`) says where to read.

{% include "shared/persistence-boundary.md" %}

## Keeping it current

This is part of every change, not a separate task:

- **You add** an interface (route, RPC, GraphQL field, topic you publish, package you publish, table others read): save it under `provides`.
- **You add** a client, consumer, connection or package use that reaches another system or resource: save it under `consumes`, pointing at that system.
- **You change** an identity (a path, method, topic name, connection host): `impact` first, then save the new entry and delete the old one, in this system and, when you change both sides, in the other.
- **You remove** code that provided or used something: delete its entry (`impact` first when others consume it).
- **You read or review** code and find a relation the mesh lacks or gets wrong: fix it, even when it was not your task.
- **The session says the mesh is empty**, or the area you touch has no entries: map the system as you work in it (see "Mapping a system").

Record only what crosses a system boundary. A function call inside the system, a test double, an example URL or a local development stub is not a relation.

## Mapping a system

1. `{{ mcp_tool_mesh }}` `file`: what this system already records.
2. Find what it **provides** with AST: route registrations and handlers, RPC service implementations, GraphQL schemas, topic producers, published packages (the manifest's name), tables it owns (migrations, schema files). API contracts (OpenAPI, AsyncAPI, proto, GraphQL SDL) and Knowledge docs list them too.
3. Find what it **consumes**: HTTP, gRPC and GraphQL clients and the base URLs they are configured with, topic consumers, internal packages in its manifests, connection strings and settings for databases, caches, search engines, object stores and brokers (configuration files, environment templates, deployment manifests, Compose files), and calls to outside APIs.
4. For each dependency, find the system it reaches: `lookup` by the host or service name the configuration uses, by the product name, or by the project name. Use the registered system it returns. A host other systems use for this one is an `alias` of it.
5. Save each entry with its evidence, then `drift` to see what still points nowhere.

Prefer fewer correct entries over many guessed ones: an entry you cannot tie to a target system is a question to report, not a relation to save.

## Naming systems without ambiguity

A relation always points at a registered system, so the same system never appears twice under different names:

- **A Graphit project** (installed here or not): its project id, name or alias. One not installed here is found with Hub search; pass its id with `target_name`.
- **An outside system** (a SaaS API, a partner, a legacy system outside {{ brand_display }}): register it once with side `external` (id such as `stripe`, display name, hosts as aliases), then point at `external:<id>`. Look it up first: another system may have registered it already, and pointing at it copies the registration.
- **A resource**: kind `resource` with its identity, no target. Use the deployed host (`postgres://orders-db/orders`), not a local development one.

`lookup` returns exact matches and similar ones. A save whose name is not registered, names several systems, or looks like a registered one is refused with the candidates: use one of them. Only when you have checked that a similar candidate is a different system, repeat the save with its id in `confirm_distinct`. Never invent a name to get past a refusal.

## Tools

| Need | Call |
| --- | --- |
| Registered systems a name, alias, host or id may mean (empty: all) | `{{ mcp_tool_mesh }}` `lookup` |
| This checkout's `.{{ brand }}/mesh.yaml` | `{{ mcp_tool_mesh }}` `file` |
| Every system, resource, outside system and edge (`versions: all` for every version) | `{{ mcp_tool_mesh }}` `graph` |
| One system's interfaces, dependencies and edges | `{{ mcp_tool_mesh }}` `system` |
| Who depends on this system (inbound edges, narrowed by `kind` and `identity`) | `{{ mcp_tool_mesh }}` `consumers` |
| What this system depends on (outbound edges) | `{{ mcp_tool_mesh }}` `providers` |
| Systems that break if an interface changes, transitively (`kind` required; `depth` 1–8, default 3) | `{{ mcp_tool_mesh }}` `impact` |
| Systems down or degraded if a system, resource or outside system becomes unavailable (`depth` 1–12, default 6) | `{{ mcp_tool_mesh }}` `outage` |
| Dependencies their target does not list, or whose target's mesh is not here | `{{ mcp_tool_mesh }}` `drift` |
| Record an interface, dependency, resource, outside system, alias or the description | `{{ mcp_tool_mesh_save }}` |
| Remove one of them | `{{ mcp_tool_mesh_delete }}` |

`system` takes a project id, name or alias (omitted: the current project) and `version` its branch. Writes are available only to roles that hold them; elsewhere, report the change with its evidence.

## Looking at the past

A save or delete never overwrites what was recorded: each change to a system's mesh in one version is a **revision**, numbered from 1 and dated, and old ones stay readable. Every read answers for the latest revision unless you ask for another.

| Need | Call |
| --- | --- |
| A system's revisions, newest first, with what each one added, changed and removed (`before` for the next page) | `{{ mcp_tool_mesh }}` `history` |
| What changed between two revisions: from `revision` or `at` to `to_revision` (default: from the one before the last to the latest) | `{{ mcp_tool_mesh }}` `compare` |
| Entries of every revision that match `query`, in every system or one, each with when it was first and last there and whether it still is | `{{ mcp_tool_mesh }}` `search` |
| The whole mesh, a system, an impact or an outage as it was at a moment | any read with `at` (an RFC 3339 time, or a date for the end of that day) |
| One system as it was in a revision | `system`, `consumers`, `providers` or `impact` with `revision` |

Use it when a question is about before (`who called this route last month?`, `when did orders stop using Redis?`), when a relation you expected is missing (`search` says whether it was removed and when), and to explain a drift (`history` of the provider shows the revision that dropped the interface). An answer from the past describes the past: say its date, and check the latest before acting on it.

## Saving

| Side | What | Example |
| --- | --- | --- |
| `provides` | an interface of this system | `{"side": "provides", "kind": "http", "identity": "GET /orders/{id}", "evidence": [{"path": "src/routes.rs", "line": 40}]}` |
| `consumes` | a dependency on another system | `{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments", "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "base URL from PAYMENTS_URL"}` |
| `consumes` | a resource it uses | `{"side": "consumes", "kind": "resource", "identity": "postgres://orders-db/orders", "evidence": [{"path": "config/database.yml", "line": 3}]}` |
| `provides` | a resource it owns | `{"side": "provides", "kind": "resource", "identity": "postgres://orders-db", "evidence": [{"path": "deploy/db.tf", "line": 1}]}` |
| `external` | an outside system | `{"side": "external", "identity": "stripe", "name": "Stripe", "aliases": ["api.stripe.com"], "note": "payment processor"}` |
| `consumes` | a call to it | `{"side": "consumes", "kind": "http", "identity": "POST /v1/charges", "target": "external:stripe", "evidence": [{"path": "src/charge.rs", "line": 12}]}` |
| `alias` | a name others use for this system | `{"side": "alias", "identity": "orders-svc.internal"}` |
| `description` | what it is for | `{"side": "description", "identity": "Order intake and history API"}` |

Evidence is required for interfaces and dependencies: the file and line where the code provides or uses it. Saving the same kind, identity and target again replaces the entry. Delete takes the same side, kind and identity (and `target` to pick one dependency among several).

## Identities

| Kind | Identity |
| --- | --- |
| `http` | `GET /orders/{}` (path parameters as `{}`; `*` for any method) |
| `grpc` | `shop.v1.OrderService/Get` |
| `graphql` | `query.order`, `mutation.cancelOrder` |
| `topic` | `kafka:orders.created`, `rabbitmq:billing`, `nats:stock.*` |
| `package` | `npm:@acme/client`, `cargo:shop-lib`, `maven:com.acme:orders-client` (internal packages only) |
| `database` (a table) | `sql:orders` |
| `resource` | `postgres://orders-db/orders`, `redis://sessions-cache`, `s3://invoices` |

A resource is a database server, cache, search engine, object store or message broker: `engine://host[/name]`. Systems naming the same server meet at one node (`resource:postgres://orders-db`). A loopback, placeholder or generic one-word host (`localhost`, `db`, `redis`) is private to the system that names it (`resource:<identity>@<project>`): record the deployed host when you can find it.

## Edges

| Status | Meaning | What to do |
| --- | --- | --- |
| `resolved` | the target lists what is used | nothing |
| `drift` | the target's mesh does not list it | fix the side that is out of date: the provider's `provides`, or this dependency |
| `external` | the target is an outside system | nothing |
| `unresolved` | the target's mesh is not here, or the entry names no target | name the target; a project without a mesh here is mapped by whoever works in it |

`impact` returns the affected systems and the consumer edges, each with evidence (`path:line`) showing where the consumer uses the contract. `outage` marks a system `down` when only synchronous dependencies (http, grpc, graphql, table, resource) lead to it, and `degraded` when a topic is on every path; packages never carry an outage.

See [references/worked-cases.md](references/worked-cases.md) for worked cases.

## Scope

Locally the mesh covers the active local projects the caller can read: a partial mesh, where a system only others point at shows as unmapped. A Broker user reads the Broker's complete mesh, built from the mesh file committed on every indexed branch, where systems they may not read are anonymous. Say which scope an answer comes from.
