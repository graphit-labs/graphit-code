# Service mesh

Graphit keeps a map of how the systems it manages depend on each other: which HTTP routes,
gRPC services, GraphQL fields, topics, packages and database tables each project **provides**,
which ones it **consumes** and from which system, which resources it connects to (database
servers, caches, search engines, object stores, message brokers) and which systems outside
Graphit it calls. "Service mesh" here means that dependency map, not a runtime proxy such as
Istio. It answers two questions before you act: *if this contract changes, what breaks?* and
*if this system or resource goes down, what is affected?*

**Agents keep the mesh.** Nothing extracts it from the code: as an agent writes, edits, reviews
or reads code that crosses a system boundary, it records the relation in the system's
`.graphit/mesh.yaml`, in the same change as the code. People edit the same file on the **Mesh**
page or with `graphit mesh save|delete`. The file is committed, so every branch has its own mesh
and each change to it is reviewed with the code it describes.

- **Locally**, every installed project's mesh is read from its own checkout and resolved against
  the others. A system other projects point at but that is not installed stays *unmapped*: the
  local mesh is partial by design.
- **On the Broker**, every project and branch its indexing workers index is in one complete
  mesh. A signed-in user sees the systems their grants allow; any other system appears as an
  anonymous node (`anon:<n>`) with its edges but without its name, versions or evidence.

The design and the wire format are in [Service mesh](../architecture/service_mesh.md).

## The file: `.graphit/mesh.yaml`

```yaml
# Graphit service mesh of this system: what it provides and what it consumes from other
# systems and resources. Agents keep it current as they work; see docs/guides/mesh.md.
description: Order intake and history API
aliases:
  - orders-svc.internal
provides:
  - kind: http
    identity: GET /orders/{}
    evidence:
      - path: src/routes.rs
        line: 40
  - kind: topic
    identity: kafka:orders.created
    evidence:
      - path: src/outbox.rs
        line: 18
consumes:
  - kind: http
    identity: POST /refunds
    target:
      project: 01J8Z3K4QW7N2B5C6D7E8F9G0H
      name: payments
    evidence:
      - path: src/refund.rs
        line: 42
    note: base URL from PAYMENTS_URL
  - kind: http
    identity: POST /v1/charges
    target:
      external: stripe
    evidence:
      - path: src/charge.rs
        line: 12
  - kind: resource
    identity: postgres://orders-db/orders
    origin: person
    evidence:
      - path: config/database.yml
        line: 3
externals:
  - id: stripe
    name: Stripe
    aliases:
      - api.stripe.com
    note: payment processor
```

| Field | Means |
|---|---|
| `description` | what the system is for, in one sentence |
| `aliases` | host and service names other systems use for this one; `lookup` finds the system by them |
| `provides` | the system's interfaces: `kind`, `identity`, optional `role` (`serves`, `publishes`, `exports`, `owns`), `version`, `evidence`, `note` |
| `consumes` | its dependencies: `kind`, `identity`, `target` (except for resources), optional `role` (`calls`, `subscribes`, `links`, `reads`, `writes`, `uses`), `version` (a package requirement), `evidence`, `note` |
| `target` | the system a dependency reaches: `project` (its id; `name` is only a reading aid) or `external` (an id from `externals`), and optionally `version`, a branch of the provider to bind to instead of its default one |
| `externals` | the systems outside Graphit this one uses: `id` (a lowercase slug, the node is `external:<id>`), `name`, `aliases` (their hosts), `note` |
| `origin` | `agent` (the default, omitted; also what the MCP tools and the CLI record) or `person`, for entries saved on the Mesh page |

| Kind | Identity |
|---|---|
| `http` | `GET /orders/{}`: path parameters as `{}` (`/orders/:id`, `/orders/{id}` and `/orders/<int:id>` are the same); no method means any |
| `grpc` | `shop.v1.OrderService/Get` |
| `graphql` | `query.order`, `mutation.cancelOrder` |
| `topic` | `kafka:orders.created`, `rabbitmq:billing`, `nats:stock.*` |
| `package` | `npm:@acme/client`, `cargo:shop-lib`: internal packages, not public libraries |
| `database` | a table: `sql:orders` |
| `resource` | `engine://host[/name]` (`postgres://orders-db/orders`, `redis://sessions-cache`, `s3://invoices`), or `engine host[/name]` |

A resource is a database server (PostgreSQL, MySQL, MariaDB, SQL Server, Oracle, MongoDB,
Cassandra, ClickHouse, Neo4j, InfluxDB, CouchDB), a cache (Redis, Valkey, Memcached), a search
engine (Elasticsearch, OpenSearch), an object store (S3, MinIO, GCS) or a message broker (Kafka,
RabbitMQ, NATS, Pulsar). Its identity drops user, password, port and options, so every system
naming the same server meets at one node. A loopback address, a placeholder (`${DB_HOST}`) or a
one-word host named after a product or role (`db`, `redis`, `cache`) says nothing about which
server is meant, so it becomes `local`, private to the system that names it: record the
deployed host when you know it.

## How agents keep it

The mesh is an instruction module of its own, on whenever AST is: a mandate in the session
context, the `graphit-mesh` skill, the MCP server instructions and the hooks.

- **Every change**: an interface added, renamed or removed, a client, consumer, connection or
  internal package added or dropped, is saved or deleted in `mesh.yaml` with the code. Before
  changing or removing an interface others use, the agent runs `impact`; before taking a system
  or resource down, `outage`.
- **Every read**: a relation the agent finds in code it reads or reviews and the mesh lacks or
  gets wrong is fixed, even outside its task.
- **An empty mesh**: the session hook says so, and the agent maps the system as it works in it:
  provided routes, RPCs, schemas, topics, packages and tables; consumed clients, topics,
  packages, resources and outside APIs, each tied to the system it reaches.
- **Hooks**: the session start reports the file's state (empty, or how many interfaces,
  dependencies and outside systems it records); the per-prompt reminder and the end-of-unit
  check include keeping the mesh current with the code.
- **Roles**: the Tracker reports the mesh entries a diff should add, update or delete; the Scout
  reads the mesh; delegates report relations and the coordinator records them.

## One name per system

A relation always points at a registered system, so the same system never shows up twice under
two names. The registry is every installed project, every project a mesh file names, every
outside system registered in any mesh file and every resource.

- `lookup` (`graphit_mesh`, `graphit mesh lookup`) returns the systems a name, alias, host or id
  may mean: **exact** matches (id, name or alias, ignoring case and punctuation) first, then
  **similar** ones.
- A save names its target by project id, name or alias, or `external:<id>`. It is refused when
  the name is unknown (`target_unknown`, with similar candidates), names several systems
  (`target_ambiguous`), or, for a project not installed here, has no `target_name`.
- Registering an outside system, an alias or a resource that looks like a registered one
  (`external_conflicts`, `alias_conflicts`, `resource_conflicts`) is refused with the candidates.
  Repeat the save with their ids in `confirm_distinct` only after checking that they are
  different systems.
- Pointing at an outside system another mesh registered copies its registration into this file.
- A project not installed here is named by its id (found with Hub search) and `target_name`.

Saves through the MCP tools and the CLI must give evidence (file and line) for every interface and dependency; on the Mesh page it is optional.

## History

Nothing recorded is overwritten. Each change to a system's mesh in one version (branch) is a new
**revision**, numbered from 1 and dated, and every earlier one stays readable. Reads answer for
the latest revision unless they ask for another.

| To | Tool operation | CLI | On the Mesh page |
|---|---|---|---|
| list a system's revisions with what each one added, changed and removed | `history` (`before`, `limit`) | `graphit mesh history` | a system's **History** tab |
| compare two revisions (default: the last change) | `compare` (`revision` or `at`, `to_revision`) | `graphit mesh compare --from 3 --to 5` | *Compare with the latest* on a revision |
| search the entries of every revision, current or removed | `search` (`query`, `system`, `kind`) | `graphit mesh search "POST /refunds"` | **History** in the toolbar |
| see the whole mesh at a moment | `graph`, `system`, `consumers`, `providers`, `impact`, `outage`, `lookup` or `drift` with `at` | `graphit mesh graph --at 2026-11-30` | **History** in the toolbar, or *View the mesh then* on a revision |
| see one system in a revision | `system`, `consumers`, `providers` or `impact` with `revision` | `graphit mesh system --revision 3` | |

- `at` is an RFC 3339 time, or a date for the end of that day in UTC. The graph is resolved from
  the revisions in force at that moment, so the statuses, impact and outage are those of then.
- A search result says since when the entry was there, and, when it is gone, the revision that
  removed it.
- A past mesh is read-only: the Mesh page shows its date and leads back to the latest.
- Only a change to what the file records adds a revision: a new commit with the same mesh does
  not.

There are two histories. **Locally**, each installation records a revision when it sees a
checkout's `mesh.yaml` change (a save, an edit, a pull or a branch switch), so it starts when the
project is first read here and is kept with the project's data on this machine. **On the
Broker**, each push of a changed mesh by an indexing worker is a revision, with its commit, so
it follows what was committed and indexed. It stays after a branch or its repository is
deleted: the branch then ends in a revision marked as having left the mesh. The file's own
history in Git is untouched by either.

## Resolution

Each dependency becomes an edge from this system:

| Dependency | Edge |
|---|---|
| a resource | to the resource node, `resolved` |
| no target | `unresolved`, to nothing |
| target an outside system | to `external:<id>`, `external` |
| target a project whose mesh is here | to it, `resolved` when it provides a matching interface (same kind and identity; any method matches any), otherwise `drift` |
| target a project whose mesh is not here | to it, `unresolved`; the node is shown as unmapped |
| target this system | no edge |

The provider is the version the target pins, or the project's default version. A drift means
one side is out of date: the provider dropped or never recorded the interface, or the consumer
records one it no longer uses.

Resources and outside systems are nodes too, so an outage can start from them:

| Node | Id | Labels |
|---|---|---|
| project | the project id | `mapped: false` when its mesh is not in this view |
| resource | `resource:postgres://orders-db`, or `resource:redis://local@<project>` when local | engine, the systems that provide (own) it, and for a local one the system it belongs to |
| external | `external:stripe` | name, hosts and note from the `externals` that register it |

## What breaks, what goes down

- **A contract changes** (`impact`): the systems that consume a matching interface of the
  system, then everything that depends on them, nearest first, with the consumer edges and
  their evidence: where each consumer uses the contract. Depth 1 to 8, default 3.
- **A system goes down** (`outage`): starting from a project, a resource or an outside system,
  every system that depends on it directly or through others. A system reached only through
  synchronous dependencies (HTTP, gRPC, GraphQL, tables, resources) is **down**; one reached
  through a topic somewhere on every path is **degraded**, since its messages stop or queue up.
  Packages are linked at build time and carry no outage. Depth 1 to 12, default 6.

Both follow every edge that reaches a system, whatever its status, so a drifted or unmapped
dependency still counts.

## Tools

```json
{"operation": "lookup", "query": "payments"}
{"operation": "file"}
{"operation": "impact", "kind": "http", "identity": "GET /orders/{}", "depth": 2}
{"operation": "outage", "system": "resource:postgres://orders-db"}
{"operation": "drift"}
{"operation": "history", "system": "payments"}
{"operation": "search", "query": "POST /refunds"}
{"operation": "graph", "at": "2026-11-30"}
{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments",
 "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "base URL from PAYMENTS_URL"}
{"side": "external", "identity": "stripe", "name": "Stripe", "aliases": ["api.stripe.com"]}
{"side": "description", "identity": "Order intake and history API"}
```

The full lists are in the [MCP tools reference](mcp_tools_reference.md) and the
[CLI reference](../reference/cli.md).

## UI

The **Mesh** page of the local UI draws the systems, resources and outside systems as nodes and
the edges coloured by kind and status, with filters by kind, status and version, and search.
Unmapped projects are drawn apart.

- A system's panel lists its description, interfaces, dependencies and evidence, and the
  **contracts in use**: each interface other systems consume, with the number of consumers.
  *What if this changes?* highlights everything that breaks and lists where each consumer uses it.
- *What if it goes down?*, on any node, highlights the systems down and degraded and lists them
  by depth with the path that reaches them.
- A local project's **mesh file** is edited from its panel: description, aliases, interfaces,
  dependencies, resources and outside systems. The target of a dependency is picked from the
  registry (exact matches first, similar ones flagged), and a refused save shows the candidates
  to choose from or to confirm as different. A drifted or unresolved edge can be retargeted or
  removed. Entries saved here have origin `person`.

- **History** opens the mesh at a chosen moment or searches every revision; a system's *History*
  tab lists its revisions ([History](#history)).

Signed in to a Broker, the same page shows the Broker's complete mesh, read-only. The Broker's
admin UI has its own Mesh page.

## Broker

Indexing workers publish the mesh of every branch they index (`PUT /v1/mesh/projects/{id}`),
built from the `.graphit/mesh.yaml` committed on that branch, right after its code graph. The
Broker resolves the edges across every project and version it holds, recomputes them on each
push, when a project leaves the catalogue and when a branch stops being indexed (deleted,
retired or excluded, or its repository deleted), and serves `GET /v1/mesh`,
`/v1/mesh/projects/{id}` and `/v1/mesh/impact` filtered by the caller's `mesh:read` grants (an
outage and a lookup are computed from the graph the caller may read), with the
[history](#history) under `/v1/mesh/projects/{id}/history`, `/compare` and `/v1/mesh/search`, which the Broker's
administrators give per project like the other modules. Developer daemons do not push: the
Broker's mesh follows what is committed and indexed.
