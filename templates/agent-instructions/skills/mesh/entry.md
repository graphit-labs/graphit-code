# {{ brand_display }} Mesh

The service mesh maps which systems provide and consume which interfaces and resources. It is extracted from every project's code, manifests and API contracts, completed by each checkout's `.{{ brand }}/mesh.yaml`, and resolved across projects and versions into consumer → provider edges. Code details stay in AST: the mesh answers which systems are involved, and each edge's evidence (`path:line`) says where to read.

{% include "shared/persistence-boundary.md" %}

## Workflow

- Before changing an interface another system uses: `impact`, then read each consumer's evidence.
- Before decommissioning or migrating a system or resource: `outage`.
- After adding a client, consumer or connection the extractor may miss (a URL built at runtime, a queue or database named in configuration): save it.
- When the graph shows a false relation: save an `ignore`.
- Report ambiguous and unresolved edges instead of guessing their provider.

See [references/worked-cases.md](references/worked-cases.md) for worked cases.

## Tools

| Need | Call |
| --- | --- |
| Every system, resource, outside host and edge (`versions: all` for every version) | `{{ mcp_tool_mesh }}` `graph` |
| One system's interfaces, dependencies and edges | `{{ mcp_tool_mesh }}` `system` |
| Who depends on this system (inbound edges, narrowed by `kind` and `identity`) | `{{ mcp_tool_mesh }}` `consumers` |
| What this system depends on (outbound edges) | `{{ mcp_tool_mesh }}` `providers` |
| Systems that break if an interface changes, transitively (`kind` required; `depth` 1–8, default 3) | `{{ mcp_tool_mesh }}` `impact` |
| Systems down or degraded if a system, resource or outside host becomes unavailable (`depth` 1–12, default 6) | `{{ mcp_tool_mesh }}` `outage` |
| Dependencies nothing provides, ambiguous or unresolved | `{{ mcp_tool_mesh }}` `drift` |
| The checkout's `.{{ brand }}/mesh.yaml` | `{{ mcp_tool_mesh }}` `declarations` |
| Record a provided or consumed relation, an alias or an ignore | `{{ mcp_tool_mesh_save }}` |
| Remove a declared relation, alias or ignore | `{{ mcp_tool_mesh_delete }}` |

`system` takes a project id or name (omitted: the current project) and `version` its branch. Writes are available only to roles that hold them; elsewhere, report the relation with its evidence.

## Identities

| Kind | Identity |
| --- | --- |
| `http` | `GET /orders/{}` (path parameters as `{}`) |
| `grpc` | `shop.v1.OrderService/Get` |
| `graphql` | `query.order` |
| `topic` | `kafka:orders.created` |
| `package` | `npm:@acme/client`, `cargo:shop-lib` |
| `database` (a table) | `sql:orders` |
| `resource` | `postgres://orders-db/orders`, `redis://local`, `s3://bucket` |

A resource is a database server, cache, search engine, object store or message broker; its identity is `engine://host[/name]`. A loopback, placeholder or generic one-word host (`db`, `redis`, `kafka`…) becomes `local`: private to the system that names it.

Graph nodes are projects, resources (`resource:postgres://orders-db` for a shared server, `resource:<identity>@<project>` for a local one) and hosts outside the mesh (`external:<host>`).

## Edges

| Status | Meaning |
| --- | --- |
| `resolved` | the provider is known and provides it |
| `ambiguous` | several systems provide it; candidates are listed |
| `drift` | the named target does not provide it (anymore) |
| `external` | a host or package outside the mesh |
| `unresolved` | no provider found |

`impact` returns the affected systems and the consumer edges, each with evidence (`path:line`) showing where the consumer uses the contract. `outage` marks a system `down` when only synchronous dependencies (http, grpc, graphql, table, resource) lead to it, and `degraded` when a topic is on every path; packages never carry an outage.

## Declarations

`.{{ brand }}/mesh.yaml` is committed with the code. It holds `aliases` (names the system answers to), `provides`, `consumes` (with the `target` project and `evidence`) and `ignore` (an exact identity, or a prefix ending in `*`). Agents write it through save and delete, recorded with origin `agent`; people edit it on the web UI's Mesh page or with `{{ brand }} mesh save|delete`.

- Consumes: `{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments", "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "URL built from configuration"}`
- Alias: `{"side": "alias", "identity": "orders-svc"}`
- Ignore: `{"side": "ignore", "kind": "database", "identity": "sql:tmp_*"}`

## Scope

Locally the mesh covers the active local projects the caller can read: a partial mesh, so a consumer outside it stays invisible. A Broker user reads the Broker's complete mesh, where systems they may not read are anonymous. Say which scope an answer comes from.
