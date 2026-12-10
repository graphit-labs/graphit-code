# Service mesh

Status: implemented in v0.5.0, resources, outage and first-class agent instructions in v0.6.0 (graphit-code and graphit-broker); the user guide is
[Service mesh](../guides/mesh.md). It describes how Graphit keeps a map of how the systems it
manages depend on each other, per version, locally for each project and complete in the Broker.

"Service mesh" here means the dependency map between systems (who calls, publishes to, links
against or reads from whom), not a runtime proxy layer such as Istio or Linkerd.

Decided (2026-12-10):
- The first delivery covers every relation kind: packages, HTTP, gRPC/GraphQL, and topics/queues and databases.
- Without a Broker, a partial mesh is resolved among the projects installed locally.
- A system the caller's grants don't cover appears as an anonymous node; it is not hidden.
- Relations found by agents are saved directly, marked `origin=agent`.
- Only indexing workers feed the Broker's mesh; developer daemons do not push. What an agent
  learns reaches the Broker through the committed `.graphit/mesh.yaml` the next time the branch
  is indexed, so the Broker's mesh follows the repositories, not uncommitted work.
- The mesh reads every file Git does not ignore, minus `.astignore` (with `.git/` and `.graphit/`
  always excluded); unlike the AST graph it keeps documentation folders, where API contracts
  often live.

## Goals

- Every Graphit project (a *system*) knows, per version, what it **provides** (interfaces) and
  what it **consumes** (dependencies), with evidence in its own code.
- The map stays current by itself: indexing (full and incremental) recomputes the affected
  files, and agents that create, find, edit or fix something touching another system record it
  through the same tools.
- The Broker aggregates every project and version in the Broker/Hub into one resolved mesh
  (consumer → provider edges), serves it to clients and UIs, and shows only what the caller's
  grants allow.
- The graphit-code UI and the Broker admin UI explore it: systems, edges, interfaces, versions,
  drift, and the impact of a change across systems.

## What exists to build on

| Need | Existing piece |
|---|---|
| System identity and versions | `ProjectId` (ULID) in `.graphit/project.json`, `VersionContext` and `lance_branch()`, the project inventory, `cluster` labels |
| Per-file extraction, full and incremental | AST YAML profiles (relation queries, `value_capture`), live graph FILE writes, the watcher |
| Library dependencies with versions | SCIP external symbols per compiler family (stored, not yet parsed into package and version) |
| Contracts | protobuf (`Service`, `RPC`) and GraphQL (`Query`, `Mutation`) labels; OpenAPI is plain YAML/JSON today |
| Versioned records | the `Corpus` pattern (Memory, Answer) over `LanceBranchStore`, Git snapshots, `corpora/<module>` in S3 |
| Broker | module and capability authorization, append-only SQL migrations, the indexing job queue and its publication hook, the Hub catalogue, the realtime hub |

Missing everywhere: route, client call, topic and package-dependency extraction; a relation
record kind; any cross-project resolution or aggregation; a graph view in either UI.

## Model

**System**: a project (`ProjectId`) at a version (branch or release). A Broker-side system also
carries the Hub release it came from (`producer`, artifact id, version, commit).

**Interface** (provided), keyed by a normalised identity:

| Kind | Identity | Sources |
|---|---|---|
| `http` | method + path template (`GET /orders/{id}`), optional host/base path | route registrations and decorators (Express, FastAPI, Spring, axum, actix, Gin, ASP.NET…), OpenAPI |
| `grpc` | `package.Service/Method` | `.proto`, generated servers |
| `graphql` | operation type + field | GraphQL schema |
| `topic` | broker kind + topic/queue/exchange name | producers' and consumers' declarations, AsyncAPI |
| `package` | ecosystem + package name (+ published version) | `Cargo.toml`, `package.json`, `go.mod`, `pom.xml`, `pyproject.toml`… |
| `database` | engine + schema/table | DDL, migrations (existing `Table`, `Column` labels) |
| `resource` | `engine://host[/name]` (`postgres://orders-db/orders`, `redis://local`, `s3://bucket`) | an `owns` declaration: the system responsible for the server |

**Dependency** (consumed): the same kinds, seen from the caller: HTTP client calls with a
literal or configured URL, generated gRPC/GraphQL clients, topic subscriptions and publishes,
manifest and lockfile dependencies (with constraint and resolved version), queries against
another system's schema, and `resource` connections (role `uses`): connection URLs, settings
keys naming a broker, search or cache host, and Compose service images. A loopback,
placeholder or generic one-word host (`db`, `redis`, `kafka`) becomes `local`.

Each interface or dependency row carries: kind, normalised identity, version (contract version,
package version or constraint), evidence (path, line span, entity key), origin (`extracted`,
`declared`, `agent`), confidence, and the project version it belongs to.

**Edge** (resolved): consumer system@version → provider system@version through an interface,
with status `resolved`, `ambiguous`, `external` (a provider outside the Broker/Hub), `drift`
(the consumer uses an interface the provider's matched version no longer offers) or
`unresolved`.

## Capture

1. **Deterministic extraction.** The `graphit-mesh` crate extracts interfaces and dependencies
   from each file of the mesh scope (every Git ignore rule plus `.astignore`): manifests and lockfiles (Cargo,
   npm, Go, Maven, PyPI, NuGet, Composer, Bundler) with real TOML, JSON, YAML and XML parsers;
   OpenAPI, AsyncAPI, proto and GraphQL contracts; route registrations, HTTP clients, gRPC and
   GraphQL clients, topic producers and consumers, and SQL statements, through per-language
   rule tables for the main frameworks. Results are cached per file by content digest, so a
   refresh re-reads only the files that changed: the first run is the full pass and every
   later one is incremental.
2. **Declarations.** `.graphit/mesh.yaml` declares the system's aliases and what code cannot show (a base URL that comes
   from the environment, a service alias, an interface owned by another team), and it is versioned
   with the code.
3. **Agents.** `graphit_mesh_save` lets an agent that creates, finds, edits or fixes something
   touching another system record it with its evidence; the entry is written to
   `.graphit/mesh.yaml` with `origin: agent`, so it is versioned and reviewed with the code it
   describes. The mandates tell agents to check `graphit_mesh` impact before changing an
   interface.

## Persistence

**Local**: each project version's mesh document and its per-file cache live in the project's
runtime directory (`mesh/<version>-<hash>.json` and `.files.json`). The sources of truth are the
checkout itself and `.graphit/mesh.yaml`, both versioned by Git, so every branch has its own mesh
and nothing needs a separate store. Every read and write refreshes the documents first (the
selected checkout and the other active ones the caller can read); the per-file cache makes that
a stat of each file plus a re-read of the changed ones, so the mesh is never stale. Local resolution matches dependencies against the
latest documents of the other projects installed on the machine, which gives a partial mesh
without a Broker.

**Broker**: indexing workers push the document of every branch they index, right after its
code graph is published (`PUT /v1/mesh/projects/{id}?version=<branch>` with the worker
credential, accepted only while that worker holds the branch's index job); a failed push is
logged and never fails the index job. Developer daemons do not push, and nobody deletes a
document: the Broker drops it within a minute once its branch is no longer indexed (deleted,
retired, excluded, or its repository deleted). The Broker accepts documents only for projects in its Hub catalogue, stores them in SQL
(a new migration), resolves edges across every project it holds (package names to the producing
project and the version matching the constraint; HTTP, gRPC, GraphQL, topic and database
identities to the systems that provide them, narrowed by aliases, hosts and explicit targets),
and recomputes on every push, on delete and when a project leaves the catalogue. Reads are
filtered by each project's `mesh:read` grant (a new `mesh` module beside the others); a system the caller cannot see appears as an
anonymous node (`anon:<n>`) with its edges but without name, versions or evidence.

## Wire contract

Both repositories mirror these JSON shapes (no shared crate). Field names are snake_case; unknown
fields are rejected.

### Mesh document (`graphit.mesh/v1`), one per project version

```json
{
  "format": "graphit.mesh/v1",
  "project": { "id": "01J…", "name": "orders" },
  "version": "main",
  "commit": "9f1c…",
  "generated_at": "2026-12-10T12:00:00Z",
  "digest": "sha256 hex of the canonical items",
  "aliases": ["orders-svc", "orders.internal"],
  "interfaces": [Item],
  "dependencies": [Item]
}
```

`Item`:

| Field | Meaning |
|---|---|
| `kind` | `http`, `grpc`, `graphql`, `topic`, `package`, `database` |
| `identity` | normalised key, see below |
| `role` | interfaces: `serves`, `publishes`, `owns`, `exports`; dependencies: `calls`, `subscribes`, `links`, `reads`, `writes` |
| `version` | contract or package version; for dependencies the constraint (`^1.2`) or resolved version |
| `attributes` | string map: `method`, `path`, `host`, `url`, `service`, `rpc`, `operation`, `field`, `broker`, `topic`, `ecosystem`, `package`, `engine`, `table`, `resolved`… |
| `target` | optional `{ "project": "<id or name>", "version": "…" }` from a declaration or an agent |
| `origin` | `extracted`, `declared` or `agent` |
| `confidence` | `high`, `medium` or `low` |
| `evidence` | up to 8 `{ "path", "start_line", "end_line" }`, repository-relative |
| `note` | optional free text (declarations and agents) |

Identities: `http` is `METHOD /path` with every parameter written `{}` (`GET /orders/{}`; `*`
for an unknown method); `grpc` is `package.Service/Method` (`Service/Method` when the package is
unknown, `package.Service/*` for a whole service); `graphql` is `query.order`, `mutation.pay`;
`topic` is `<broker>:<name>` (`kafka:orders.created`, `rabbitmq:payments`, `sqs:…`, `nats:…`,
`pubsub:…`, `redis:…`, `amqp:…` when unknown); `package` is `<ecosystem>:<name>` (`cargo:`,
`npm:`, `go:`, `maven:group:artifact`, `pypi:`, `nuget:`, `gem:`, `composer:`); `database` is
`<engine>:<schema.table>` or `sql:<table>` when the engine is unknown; `resource` is
`<engine>://<host>[/<name>]` with the engine normalised (`postgres`, `mysql`, `mariadb`,
`sqlserver`, `oracle`, `mongodb`, `redis`, `memcached`, `rabbitmq`, `kafka`, `nats`,
`elasticsearch`, `opensearch`, `clickhouse`, `cassandra`, `neo4j`, `influxdb`, `couchdb`, `s3`,
`gcs`, `dynamodb`, `sqs`, `pulsar`) and the host lower case without user, port or options.

### Graph (`graphit.mesh.graph/v1`)

```json
{
  "format": "graphit.mesh.graph/v1",
  "scope": "local",
  "systems": [{
    "id": "01J…", "node": "project", "name": "orders", "anonymous": false,
    "version": "main", "versions": ["main", "release/1"],
    "aliases": ["orders-svc"], "labels": { "role": ["api"] },
    "interfaces": 12, "dependencies": 7, "updated_at": "…"
  }],
  "edges": [{
    "id": "stable hash", "kind": "http", "identity": "GET /orders/{}",
    "from": { "system": "01J…", "version": "main" },
    "to": { "system": "01K…", "version": "main" },
    "status": "resolved", "origins": ["extracted"], "version": "^1.2",
    "evidence": [{ "path": "src/client.rs", "start_line": 10, "end_line": 12 }]
  }]
}
```

`systems` holds one node per system, also with `version=all`: `version` is the default version
the graph starts from and `versions` every stored one; edges carry the versions on both ends.
`node` is `project`, `resource` or `external`. Resource nodes (`resource:<engine>://<host>`, or
`resource:<identity>@<project>` for a local one) and outside hosts (`external:<host>`) follow
the projects; their `name` is the identity or host, their version is null and their `labels`
hold `engine`, `owner` (projects with an `owns` interface on it) and `local_to`. `to` is null
for `unresolved` edges and for `external` packages; an `external` call with a host points at its
`external:` node. `target` is the project a declaration named,
else the host the code called. Statuses: `resolved`, `ambiguous` (several providers; `to` is the
first by name and `candidates` lists all as `{system, version}`), `external` (no system in scope
provides it), `drift` (the targeted or host-named system does not provide the interface),
`unresolved`. An anonymous system (one the reader may not see) has `id` `anon:<n>`, `anonymous:
true`, no `name`, `version` or aliases, zero counts and no `versions`; edges touching it carry
no evidence and no `target`.

System detail:

```json
{
  "format": "graphit.mesh.system/v1",
  "scope": "local",
  "system": SystemNode,
  "document": MeshDocument,
  "inbound": [Edge],
  "outbound": [Edge]
}
```

Impact, nearest first; `path` lists the edge ids from the changed interface to the system:

```json
{
  "format": "graphit.mesh.impact/v1",
  "scope": "local",
  "origin": { "system": "01K…", "version": "main" },
  "kind": "http",
  "identity": "POST /pay",
  "systems": [{ "system": SystemNode, "depth": 1, "path": ["edge id"] }],
  "edges": [Edge]
}
```

`edges` holds every edge on a path, with the consumer's evidence. The first hop is an edge of
the kind whose identity matches the interface in either direction; later hops any edge. Statuses
`resolved`, `ambiguous` (through its candidates) and `drift` carry an impact.

Outage of a node (project, resource or outside host), computed by the client from the graph the
caller may read, so the local mesh and the Broker's answer the same way:

```json
{
  "format": "graphit.mesh.outage/v1",
  "scope": "broker",
  "origin": SystemNode,
  "systems": [{ "system": SystemNode, "effect": "down", "depth": 1, "path": ["edge id"] }],
  "edges": [Edge]
}
```

An outage travels from provider to consumer along `resolved`, `ambiguous`, `drift` and
`external` edges. `http`, `grpc`, `graphql`, `database` and `resource` edges make the consumer
`down`; a `topic` edge makes it `degraded` (its messages stop or queue up), and a system is
`down` only when a path of synchronous edges reaches it; `package` edges carry nothing. Entries
are sorted by effect, depth and id; depth 1 to 12, default 6.

Errors are `{"error": {"code": …}}`; `mesh_system_not_found` names an unknown system.

### Resolution

The Broker and the client resolve with the same rules, starting from each system's default
version (`main`, else `master`, else the most recently updated), or from every version.

1. A dependency the system satisfies itself produces no edge.
2. Matching is per kind: `http` methods equal or either `*`, the same number of path segments,
   each equal or either `{}`; `grpc` exact, an unqualified `Service/Method` matching the end of a
   qualified one, or `pkg.Service/*` matching any method; `topic` names equal and brokers equal
   or either the generic `topic`; other kinds exact.
3. A `target` pins the provider: an unknown project is `unresolved`, a known one that lacks the
   interface is `drift`. Without a target, a host equal to a system's name or alias, or whose
   first DNS label is, pins it the same way.
4. Otherwise every other system whose provider version satisfies the dependency is a candidate.
   The provider version of a package dependency with a semver requirement is the highest
   version whose exported package matches it; every other dependency binds the default version.
5. A `resource` dependency always resolves to its resource node: the server for a named host,
   or the identity scoped to the system for a `local` one. It never satisfies itself.
6. No candidate: a package, or an `http`/`grpc`/`graphql` call with a host (pointing at
   `external:<host>`), is `external`; a `database`
   dependency produces no edge (tables nobody owns are private); anything else is `unresolved`.
   One candidate is `resolved`; several are `ambiguous`.
7. The edge id is the hex of the first 16 bytes of SHA-256 over `from.system`, `from.version`,
   `kind`, `identity` and `to.system` (empty when none), each followed by a zero byte. Edges with
   the same id merge their origins and evidence (at most 8).

### Endpoints

| Where | Route |
|---|---|
| Broker, worker push | `PUT /v1/mesh/projects/{project_id}?version=<v>` (document) |
| Broker, reads | `GET /v1/mesh` (graph; `version=default\|all`, `kind=`), `GET /v1/mesh/projects/{project_id}?version=` (system), `GET /v1/mesh/impact?project=&version=&kind=&identity=&depth=` |
| Broker admin | `GET /admin/api/v1/mesh`, `/admin/api/v1/mesh/projects/{project_id}` |
| Graphit Code UI | `GET /api/mesh`, `/api/mesh/system?project=&version=`, `/api/mesh/impact?…`, `/api/mesh/outage?project=<node id>&depth=` (local resolution, or the Broker's graph when a Broker is configured); local only: `GET /api/mesh/declarations?project=&version=`, `POST /api/mesh/save` and `/api/mesh/delete` (`{selection: {project_id, project_version}, input}`, saved with the `declared` origin) |

## Reads

- MCP and CLI: `graphit_mesh` with operations `graph`, `system` (what one system provides and
  consumes), `consumers` and `providers` of an interface, `impact` (systems affected by
  changing an interface, transitively, with where each consumer uses it), `outage` (systems
  down or degraded when a system, resource or outside host is unavailable), `drift` and
  `declarations`; agents learn them from the mesh mandate and the `graphit-mesh` skill, present
  wherever the other modules' are and enabled with the AST module; `graphit_mesh_save` and
  `graphit_mesh_delete` edit `.graphit/mesh.yaml` (Root agents only; Scout and Tracker read the
  mesh of the project they run in). A Broker user over web MCP reads the Broker's mesh.
- HTTP: `/api/mesh/*` in the local UI (local partial mesh, or the Broker's when signed in) and
  `/v1/mesh/*` plus `/admin/api/v1/mesh` on the Broker.
- UI: a Mesh page in both UIs with a graph view (systems, resources and outside hosts as nodes,
  edges coloured by kind and status), filters by kind, team/cluster label and version, a system
  panel (interfaces, dependencies, contracts in use, evidence links into the code view), a
  version switcher, and a drift list. The code UI also answers *what if this changes* (impact
  with consumer evidence) and *what if it goes down* (outage) as overlays on the graph, and
  edits a local project's declarations. The
  graph uses a mature library (Cytoscape.js with an ELK layout, which handles a few thousand
  nodes) and the usual i18n in English and Portuguese.

## Delivery

graphit-code and graphit-broker change together, without compatibility shims, in one release.

1. The `graphit-mesh` crate (model, extractors, cache, resolver), the `graphit_mesh` tools with declarations and agent writes.
2. Extractors: manifests and lockfiles, SCIP externals, contracts, then route, client and topic
   profile queries for the main frameworks, each with fixtures.
3. Broker: module and grants, migration, push endpoint, resolver, recompute on push and
   delete, read API, admin Mesh page.
4. UIs: prototype with mock data for review, then the Mesh pages in both apps.
5. End to end with the Broker, MinIO and the databases in containers: two or more fixture
   systems calling each other across versions.
