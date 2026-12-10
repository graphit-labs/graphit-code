# Service mesh

Graphit keeps a map of how the systems it manages depend on each other: which HTTP routes,
gRPC services, GraphQL fields, topics, packages and database tables each project **provides**,
which ones it **consumes**, which resources it connects to (database servers, caches, search
engines, object stores, message brokers), and which other project (and which version of it) is
on the other end. "Service mesh" here means that dependency map, not a runtime proxy such as
Istio. It answers two questions before you act: *if this contract changes, what breaks?* and
*if this system or resource goes down, what is affected?*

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
| `resource` | `owns` in `mesh.yaml` (the system responsible for it) | connection URLs, settings keys and Compose services, see below | `postgres://orders-db/orders` |

Manifests and lockfiles cover Cargo (`Cargo.lock` for resolved versions), npm (`package-lock.json`),
Go modules, Maven, Gradle, PyPI (`pyproject.toml`, `requirements*.txt`), NuGet, Composer and Bundler. Path parameters are normalised
(`/orders/:id`, `/orders/{id}` and `/orders/<int:id>` all become `/orders/{}`), so a client call
matches the route that serves it.

Each file's extraction is cached by size, modification time and digest, so only changed files
are read again. A read refreshes the mesh of the checkout first, so it is never stale.

### Resources

A resource is infrastructure a system connects to rather than another system's code: a
database server (PostgreSQL, MySQL, MariaDB, SQL Server, Oracle, MongoDB, Cassandra, ClickHouse,
Neo4j, InfluxDB, CouchDB), a cache (Redis, Valkey, Memcached), a search engine (Elasticsearch,
OpenSearch), an object store (S3, MinIO, GCS) or a message broker (Kafka, RabbitMQ, NATS,
Pulsar). They are read from:

- connection URLs in code and configuration: `postgres://…`, `jdbc:postgresql://…`,
  `jdbc:sqlserver://…;databaseName=…`, `jdbc:oracle:thin:@…`, `mongodb+srv://…`, `redis://…`,
  `amqp://…`, `s3://bucket`, `arn:aws:s3:::bucket` and the like;
- settings keys in configuration files (`.env*`, `.properties`, YAML, TOML, INI, `*config*.json`)
  that name a host: `spring.kafka.bootstrap-servers`, `ELASTICSEARCH_URL`, `REDIS_HOST`, …;
- the images of Compose services (`postgres:16`, `bitnami/kafka`, `minio/minio`, …), with low
  confidence.

Tests, fixtures and examples are skipped. The identity is `engine://host[/name]`, without user,
password, port or options; `name` is the database, so every system that names the same server
meets at one node. A loopback address, a placeholder (`${DB_HOST}`) or a one-word host named
after a product or role (`db`, `redis`, `kafka`, `cache`) says nothing about which server is
meant, so it becomes `local`: `redis://local` is private to the system that names it. Declare
the real server in `mesh.yaml` when it matters.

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

Resources and hosts outside the mesh are nodes too, so an outage can start from them:

| Node | Id | Edges into it |
|---|---|---|
| project | the project id | everything above |
| resource | `resource:postgres://orders-db`, or `resource:redis://local@<project>` when local | `resource` dependencies, always `resolved`; the projects that declare `owns` are its `owner` label |
| external | `external:api.stripe.com` | HTTP, gRPC and GraphQL calls to a host no system answers to, status `external` |

## What breaks, what goes down

- **A contract changes** (`impact`): the systems that consume a matching interface of the
  system, then everything that depends on them, nearest first, with the consumer edges and
  their evidence: where each consumer uses the contract. Depth 1 to 8, default 3.
- **A system goes down** (`outage`): starting from a project, a resource or an outside host,
  every system that depends on it directly or through others. A system reached only through
  synchronous dependencies (HTTP, gRPC, GraphQL, tables, resources) is **down**; one reached
  through a topic somewhere on every path is **degraded**, since its messages stop or queue up.
  Packages are linked at build time and carry no outage. Depth 1 to 12, default 6.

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
  `owns`, `exports` for interfaces; `calls`, `subscribes`, `links`, `reads`, `writes`, `uses` for
  dependencies; a resource is `owned` or `used`), a resource identity is a URL or
  `engine host[/name]` (`postgres orders-db/orders`), `version` (a semver requirement for a package), `target` (`project` id or name,
  and `version`), `evidence`, `note`. `origin` is `declared` (the default) or `agent`.
- `ignore`: extracted items that are wrong for this system; an identity ending in `*` is a prefix.

Agents write this file through `graphit_mesh_save` and `graphit_mesh_delete`. You can edit it on
the **Mesh** page of the local UI, with `graphit mesh save` and `graphit mesh delete`, or by hand.

## Agents

The mesh has its own mandate and skill (`graphit-mesh`), next to the other modules', in every
agent profile, the MCP server instructions and the session hook. They tell agents to check
`impact` before changing an interface another system uses, `outage` before taking a system or
resource down, migrating or decommissioning it, and to record a relation they create, find or
fix with `graphit_mesh_save`. The mesh is on whenever the AST module is. The Scout and Tracker
roles read the mesh of the project they run in.

```json
{"operation": "impact", "kind": "http", "identity": "GET /orders/{}", "depth": 2}
{"operation": "outage", "system": "resource:postgres://orders-db"}
{"operation": "consumers"}
{"operation": "drift"}
{"operation": "declarations"}
{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments",
 "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "base URL from PAYMENTS_URL"}
```

## UI

The **Mesh** page of the local UI draws the systems, resources and outside hosts as nodes and
the edges coloured by kind and status, with filters by kind, status and version, and search.

- A system's panel lists its interfaces, dependencies and evidence, and the **contracts in use**:
  each interface other systems consume, with the number of consumers. *What if this changes?*
  highlights everything that breaks and lists where each consumer uses it.
- *What if it goes down?*, on any node, highlights the systems down and degraded and lists them
  by depth with the path that reaches them.
- A resource's panel shows its engine, owners and consumers.
- On the local mesh, a project's **declarations** can be added and removed from its panel
  (aliases, provided and consumed relations with a target project, ignores), and an edge can be
  marked as not a real dependency or given its provider. They are saved to the project's
  `.graphit/mesh.yaml` with the `declared` origin.

Signed in to a Broker, the same page shows the Broker's complete mesh, read-only. The Broker's
admin UI has its own Mesh page.

## Broker

Indexing workers publish the mesh of every branch they index (`PUT /v1/mesh/projects/{id}`)
right after its code graph. The Broker resolves the edges across every project and version it
holds, recomputes them on each push, when a project leaves the catalogue and when a branch
stops being indexed (deleted, retired or excluded, or its repository deleted), and serves
`GET /v1/mesh`, `/v1/mesh/projects/{id}` and `/v1/mesh/impact` filtered by the caller's
`mesh:read` grants (an outage is computed from the graph the caller may read), which the Broker's administrators give per project like the other modules.
Developer daemons do not push: the Broker's mesh follows what is indexed from the repositories.
