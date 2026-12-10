# Service mesh

Graphit keeps a map of how the systems it manages depend on each other: which HTTP routes,
gRPC services, GraphQL fields, topics, packages and database tables each project **provides**,
which ones it **consumes**, and which other project (and which version of it) is on the other
end. "Service mesh" here means that dependency map, not a runtime proxy such as Istio.

- **Locally**, each project's mesh is read from its own checkout, and its dependencies are
  resolved against the other projects installed on the machine. A system that is not installed
  stays unresolved: the local mesh is partial by design.
- **On the Broker**, every project and branch its indexing workers index is in one complete
  mesh. A signed-in user sees the systems their grants allow; any other system appears as an
  anonymous node (`anon:<n>`) with its edges but without its name, versions or evidence.

The design and the wire format are in [Service mesh](../architecture/service_mesh.md).

## What is read

Every file of the checkout that Git does not ignore (the `.gitignore` files, `.git/info/exclude`,
`core.excludesFile`) and that `.astignore` does not exclude. Documentation folders are read too,
since API contracts often live there.

| Kind | Provided (interface) | Consumed (dependency) | Identity |
|---|---|---|---|
| `http` | route registrations of the main frameworks; OpenAPI paths | HTTP client calls with a literal URL or path | `GET /orders/{}` |
| `grpc` | `.proto` services | generated client stubs | `shop.v1.OrderService/Get` |
| `graphql` | schema `Query`, `Mutation`, `Subscription` fields | operations in code and `.graphql` files | `query.order` |
| `topic` | producers; AsyncAPI publish channels | consumers and subscriptions; AsyncAPI subscribe channels | `kafka:orders.created` |
| `package` | the package a manifest publishes | manifest dependencies, versions from lockfiles | `npm:left-pad`, `cargo:serde` |
| `database` | tables created by migrations | tables read or written by SQL | `sql:orders` |

Manifests and lockfiles cover Cargo (`Cargo.lock` for resolved versions), npm (`package-lock.json`),
Go modules, Maven, Gradle, PyPI (`pyproject.toml`, `requirements*.txt`), NuGet, Composer and Bundler. Path parameters are normalised
(`/orders/:id`, `/orders/{id}` and `/orders/<int:id>` all become `/orders/{}`), so a client call
matches the route that serves it.

Each file's extraction is cached by size, modification time and digest, so only changed files
are read again. A read refreshes the mesh of the checkout first, so it is never stale.

## Resolution

A dependency becomes an edge to the system that provides it:

1. a `target` declared in `mesh.yaml` wins;
2. otherwise a call to a host matches the system that declares that host among its `aliases`;
3. otherwise the system that provides the identity, by kind (a package by its name and the
   version that satisfies the requirement, a route by method and path, a topic by broker and name).

Each edge has a status:

| Status | Means |
|---|---|
| `resolved` | one system provides it, in a version that satisfies the dependency |
| `ambiguous` | several systems provide it; they are listed as `candidates` |
| `drift` | the system it points at (by `target` or alias) is known but does not provide it, or not in a satisfying version: a removed route, a renamed topic, a package requirement no version meets |
| `unresolved` | no known system provides it, and it names no outside host |
| `external` | a package no managed project publishes, or a call to a host outside the mesh |

A read of a table no other system owns makes no edge.

## Declarations: `.graphit/mesh.yaml`

What code cannot show goes in `.graphit/mesh.yaml`. It is committed and reviewed with the code it
describes, so every branch has its own declarations.

```yaml
# Service mesh declarations. See docs/guides/mesh.md.
aliases:
  - orders-svc
  - orders.internal
provides:
  - kind: topic
    identity: kafka:orders.created
    note: published by the outbox relay, not by this code
consumes:
  - kind: http
    identity: POST /refunds
    target:
      project: payments
    origin: agent
    evidence:
      - path: src/refund.rs
        line: 42
    note: base URL comes from PAYMENTS_URL
ignore:
  - kind: database
    identity: sql:tmp_*
```

- `aliases`: host and service names this system answers to; calls to those hosts resolve here.
- `provides` and `consumes`: `kind`, `identity`, and optionally `role` (`serves`, `publishes`,
  `owns`, `exports` for interfaces; `calls`, `subscribes`, `links`, `reads`, `writes` for
  dependencies), `version` (a semver requirement for a package), `target` (`project` id or name,
  and `version`), `evidence`, `note`. `origin` is `declared` (the default) or `agent`.
- `ignore`: extracted items that are wrong for this system; an identity ending in `*` is a prefix.

Agents write this file through `graphit_mesh_save` and `graphit_mesh_delete`, and you can too with
`graphit mesh save` and `graphit mesh delete`, or by hand.

## Agents

The AST mandate tells agents to check `graphit_mesh` (`impact`) before changing an interface
another system uses, and to record a relation they create, find or fix with `graphit_mesh_save`.
The Scout and Tracker roles read the mesh of the project they run in.

```json
{"operation": "impact", "kind": "http", "identity": "GET /orders/{}", "depth": 2}
{"operation": "consumers"}
{"operation": "drift"}
{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments",
 "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "base URL from PAYMENTS_URL"}
```

## UI

The **Mesh** page of the local UI draws the systems as nodes and the edges coloured by kind and
status, with filters by kind, status and version, a panel per system (interfaces, dependencies,
evidence), the impact of an interface, and the drift list. Signed in to a Broker, the same page
shows the Broker's complete mesh. The Broker's admin UI has its own Mesh page.

## Broker

Indexing workers publish the mesh of every branch they index (`PUT /v1/mesh/projects/{id}`)
right after its code graph. The Broker resolves the edges across every project and version it
holds, recomputes them on each push, when a project leaves the catalogue and when a branch
stops being indexed (deleted, retired or excluded, or its repository deleted), and serves
`GET /v1/mesh`, `/v1/mesh/projects/{id}` and `/v1/mesh/impact` filtered by the caller's
`mesh:read` grants, which the Broker's administrators give per project like the other modules.
Developer daemons do not push: the Broker's mesh follows what is indexed from the repositories.
