# Service mesh

Status: implemented in v0.5.0; resources, outage and agent instructions in v0.6.0; agent-maintained
(no extraction) with a strict registry of system names in v0.7.0; revision history in v0.8.0
(graphit-code and graphit-broker). The user guide is [Service mesh](../guides/mesh.md). It describes how Graphit
keeps a map of how the systems it manages depend on each other, per version, locally for each
project and complete in the Broker.

"Service mesh" here means the dependency map between systems (who calls, publishes to, links
against or reads from whom), not a runtime proxy layer such as Istio or Linkerd.

Decided (2026-12-10):
- The map covers every relation kind: packages, HTTP, gRPC, GraphQL, topics, tables and
  resources (database servers, caches, search engines, object stores, message brokers).
- Without a Broker, a partial mesh is resolved among the projects installed locally.
- A system the caller's grants don't cover appears as an anonymous node; it is not hidden.
- Only indexing workers feed the Broker's mesh; developer daemons do not push. What an agent
  records reaches the Broker through the committed `.graphit/mesh.yaml` the next time the branch
  is indexed, so the Broker's mesh follows the repositories, not uncommitted work.

Decided (v0.7.0), replacing the deterministic extractors of v0.5.0 and v0.6.0:
- **Agents maintain the mesh.** Nothing extracts it from code: rule tables for frameworks,
  clients and configuration were costly to keep right and still missed what matters (URLs from
  the environment, which system a host is). The agent that writes, edits, reviews or reads the
  code records the relations in the same change, as part of its instructions.
- **`.graphit/mesh.yaml` is the whole mesh of a system**, committed with its code, so every
  branch has its own and each change is reviewed with the code it describes.
- **Strict registry.** Every relation points at a registered system (a Graphit project or an
  outside system registered in some mesh file). The tools refuse free names, names matching
  several systems and new names that look like registered ones, and return the candidates, so
  one system never appears under two names.

Decided (v0.8.0):
- **The mesh has a history on both sides.** A change never overwrites what was stored: it adds a
  revision, and reads without a revision or a time answer for the latest.
- What is stored is each system version's documents, not graphs: a past graph is resolved on
  demand from the revisions in force at that moment, with the same rules as the present one.
- "Version" keeps meaning a branch; a point in its history is a "revision".

## Model

**System**: a project (`ProjectId`) at a version (its branch).

**Interface** (`provides`) and **dependency** (`consumes`), keyed by kind and a normalised
identity:

| Kind | Identity |
|---|---|
| `http` | `METHOD /path` with every parameter written `{}` (`GET /orders/{}`; `*` or no method for any) |
| `grpc` | `package.Service/Method` (`Service/Method` when the package is unknown, `package.Service/*` for a whole service) |
| `graphql` | `query.order`, `mutation.pay`, `subscription.…` |
| `topic` | `<broker>:<name>` (`kafka:orders.created`, `rabbitmq:payments`, `sqs:…`, `nats:…`) |
| `package` | `<ecosystem>:<name>` (`cargo:`, `npm:`, `go:`, `maven:group:artifact`, `pypi:`, `nuget:`, `gem:`, `composer:`) |
| `database` | `<engine>:<schema.table>`, or `sql:<table>` when the engine is unknown |
| `resource` | `<engine>://<host>[/<name>]`, the engine normalised (`postgres`, `mysql`, `mariadb`, `sqlserver`, `oracle`, `mongodb`, `redis`, `memcached`, `rabbitmq`, `kafka`, `nats`, `elasticsearch`, `opensearch`, `clickhouse`, `cassandra`, `neo4j`, `influxdb`, `couchdb`, `s3`, `gcs`, `dynamodb`, `sqs`, `pulsar`) and the host lower case without user, port or options; a loopback, placeholder or generic one-word host becomes `local` |

A dependency other than a resource has a **target**: a project id (with the project's name as
written, for reading) or an outside system id, and optionally the provider version to bind to.
An **outside system** is registered in `externals` with an id (a lowercase slug), a name, its
hosts as aliases and a note; any mesh file that points at it carries the registration.

## Capture

1. **Agents.** The mesh is a sixth instruction module, enabled with AST: a `mesh_rule` mandate
   (keep the mesh current in the same change; look the system up before naming it; `impact`
   before changing an interface, `outage` before taking something down), the `graphit-mesh`
   skill (keeping it current, mapping a system, naming systems without ambiguity, the file
   format, worked cases), the session hook (the file's state: empty, unreadable, or its counts),
   the per-prompt and end-of-unit reminders, the Tracker (mesh entries a diff should add,
   update or delete) and the Scout (reads). Agents write through `graphit_mesh_save` and
   `graphit_mesh_delete` with evidence (`path:line`); a delegate reports and its coordinator
   records.
2. **People.** The Mesh page edits a local project's file (origin `person`, evidence optional);
   the CLI's `graphit mesh save|delete` goes through the same checks as the MCP tools.

### The registry and strict writes

The registry is every project installed here, every project a mesh file targets (with its
recorded name), every outside system in any mesh file (merged by id, aliases unioned) and every
resource. `lookup` compares a query with ids, names and aliases after lower-casing and dropping
punctuation: equal is an **exact** match, otherwise names sharing a significant word (generic
words such as `api` or `www` aside), one word containing another, or words with a close
Jaro-Winkler score are **similar**. A query with `://` only matches resources.

A save resolves its target against the registry:

| Case | Result |
|---|---|
| one exact match | the system's id (and its name, recorded as `target.name`) |
| `external:<id>` registered | that outside system; its registration is copied into this file |
| several exact matches | `target_ambiguous`, with the candidates |
| no match | `target_unknown`, with the similar candidates; a ULID with `target_name` names a project not installed here |
| this system, or a resource | `target_is_self`, `target_is_resource` |

Registering an outside system or an alias, or recording a resource, that is similar to a
registered system fails with `external_conflicts`, `alias_conflicts` or `resource_conflicts`
unless every candidate's id is in `confirm_distinct`; an id or alias another system already has
fails with `external_taken` or `alias_taken`. An agent save without evidence fails with
`evidence_required`. Deleting an outside system that a dependency still uses fails with
`external_in_use`. Error messages list candidates as `Name (id, kind); …`.

## Persistence

**Local**: `.graphit/mesh.yaml` in the checkout is the source of truth. Each project version's
documents are kept in the project's runtime directory, one file per revision
(`mesh/<version>-<hash>/<revision>.json`, format `graphit.mesh.revision/v1`), and a new one is
added when the file's content changes; every read and write refreshes the documents
of the selected checkout and of the other active projects the caller can read, so the mesh is
never stale. Local resolution matches dependencies against those documents, which gives a
partial mesh without a Broker.

**Broker**: indexing workers build the document of every branch they index from its committed
`.graphit/mesh.yaml` and push it right after its code graph is published (`PUT
/v1/mesh/projects/{id}?version=<branch>` with the worker credential, accepted only while that
worker holds the branch's index job); a failed push is logged and never fails the index job.
Developer daemons do not push, and nobody deletes a document: the Broker drops it within a
minute once its branch is no longer indexed (deleted, retired, excluded, or its repository
deleted). The Broker accepts documents only for projects in its Hub catalogue, stores them in
SQL, resolves edges across every project it holds with the rules below, and recomputes on every
push, on delete and when a project leaves the catalogue. Every push that changes a document also
adds a row to `mesh_revisions` in the same transaction, and dropping a branch's document adds a
`retired` one; nothing deletes revisions. Reads are filtered by each project's
`mesh:read` grant; a system the caller cannot see appears as an anonymous node (`anon:<n>`)
with its edges but without name, versions, evidence or notes.

## Wire contract

Both repositories mirror these JSON shapes (no shared crate). Field names are snake_case;
unknown fields are rejected.

### The file (`.graphit/mesh.yaml`)

`description?`, `aliases[]`, `provides[]`, `consumes[]`, `externals[]`. An entry is `kind`,
`identity`, `role?`, `version?`, `target?` (`{project, name?}` or `{external}`, plus
`version?`), `origin?` (`agent` when omitted, or `person`), `evidence[]` (`{path, line?,
end_line?}`), `note?`. An outside system is `{id, name, aliases[], note?}`. `graphit_mesh`
`file` returns it as `graphit.mesh.file/v1`: `{format, system: {id, name}, version, file, mesh}`.

### Mesh document (`graphit.mesh/v2`), one per project version, built from the file

```json
{
  "format": "graphit.mesh/v2",
  "project": { "id": "01J…", "name": "orders" },
  "version": "main",
  "commit": "9f1c…",
  "generated_at": "2026-12-10T12:00:00Z",
  "digest": "sha256 hex of the content, without generated_at",
  "description": "Order intake and history API",
  "aliases": ["orders-svc.internal"],
  "externals": [{ "id": "stripe", "name": "Stripe", "aliases": ["api.stripe.com"] }],
  "interfaces": [Item],
  "dependencies": [Item]
}
```

`Item`: `kind`, `identity` (normalised), `role` (interfaces: `serves`, `publishes`, `owns`,
`exports`; dependencies: `calls`, `subscribes`, `links`, `reads`, `writes`, `uses`; filled from
the side and kind when the file omits it), `version?`, `target?` (`{project?, name?, external?,
version?}`, exactly one of `project` and `external`), `origin` (`agent` or `person`), `evidence`
(up to 8 `{path, start_line, end_line}`, repository-relative), `note?`.

### Graph (`graphit.mesh.graph/v2`)

```json
{
  "format": "graphit.mesh.graph/v2",
  "scope": "local",
  "systems": [{
    "id": "01J…", "node": "project", "name": "orders", "description": "…",
    "anonymous": false, "mapped": true,
    "version": "main", "versions": ["main", "release/1"],
    "aliases": ["orders-svc.internal"], "labels": {},
    "interfaces": 12, "dependencies": 7, "updated_at": "…"
  }],
  "edges": [{
    "id": "stable hash", "kind": "http", "identity": "POST /refunds",
    "from": { "system": "01J…", "version": "main" },
    "to": { "system": "01K…", "version": "main" },
    "status": "resolved", "origins": ["agent"], "version": null,
    "evidence": [{ "path": "src/refund.rs", "start_line": 42, "end_line": 42 }],
    "note": "base URL from PAYMENTS_URL"
  }]
}
```

`systems` holds one node per system, also with `version=all`: `version` is the default version
the graph starts from and `versions` every stored one; edges carry the versions on both ends.
`node` is `project`, `resource` or `external`. After the projects with a document come the
nodes edges reach without one: resources (`resource:<engine>://<host>`, or
`resource:<identity>@<project>` for a local one; `labels` hold `engine`, `owner`, the systems
that provide it, and `local_to`), outside systems (`external:<id>`, named and described by the
merged registrations, hosts as aliases) and projects whose mesh is not in this view (`mapped:
false`, named by the first `target.name` that points at them). An anonymous system has `id`
`anon:<n>`, `anonymous: true`, no `name`, `description`, `version` or aliases, zero counts and
no `versions`; edges touching it carry no evidence and no note.

Statuses: `resolved` (the target provides a matching interface; resource edges always),
`drift` (the target's document does not list it), `external` (the target is an outside system)
and `unresolved` (no target, `to` null; or a project target without a document here, `to` set
and the node unmapped).

System detail (`graphit.mesh.system/v2`): `{format, scope, system: SystemNode, document:
MeshDocument, inbound: [Edge], outbound: [Edge]}`.

Lookup (`graphit.mesh.lookup/v1`): `{format, query, systems: [{id, node, name, aliases, mapped,
match: "exact"|"similar"}]}`, exact matches first. On the Broker it is computed by the client
from the graph the caller may read, without anonymous nodes.

Impact, nearest first; `path` lists the edge ids from the changed interface to the system:

```json
{
  "format": "graphit.mesh.impact/v2",
  "scope": "local",
  "origin": { "system": "01K…", "version": "main" },
  "kind": "http",
  "identity": "POST /pay",
  "systems": [{ "system": SystemNode, "depth": 1, "path": ["edge id"] }],
  "edges": [Edge]
}
```

`edges` holds every edge on a path, with the consumer's evidence. The first hop is an edge of
the kind whose identity matches the interface in either direction; later hops any edge. Every
edge with a `to` carries an impact, whatever its status.

Outage of a node (project, resource or outside system), computed by the client from the graph
the caller may read, so the local mesh and the Broker's answer the same way:

```json
{
  "format": "graphit.mesh.outage/v2",
  "scope": "broker",
  "origin": SystemNode,
  "systems": [{ "system": SystemNode, "effect": "down", "depth": 1, "path": ["edge id"] }],
  "edges": [Edge]
}
```

An outage travels from provider to consumer along every edge with a `to`. `http`, `grpc`,
`graphql`, `database` and `resource` edges make the consumer `down`; a `topic` edge makes it
`degraded` (its messages stop or queue up), and a system is `down` only when a path of
synchronous edges reaches it; `package` edges carry nothing. Entries are sorted by effect, depth
and id; depth 1 to 12, default 6.

Errors are `{"error": {"code", "message"}}`; `mesh_system_not_found` names an unknown system, and
`file` for a version other than the checked-out one is `mesh_version_not_checked_out`.

### History

A revision is one system version's document at a moment: `revision` (from 1, per project and
version) and `recorded_at` (RFC 3339, UTC, microseconds, always later than the one before).
A document equal to the latest, its commit and generation time aside, adds none. A read of the
past carries `as_of`, and a system detail `revision: {revision, recorded_at}`.

`Change`: `{change: "added"|"changed"|"removed", part: "description"|"alias"|"external"|
"interface"|"dependency", kind?, identity, role?, target?, name?, text?, fields?}`. Entries are
matched by part, kind, identity and target (and an interface's or dependency's role); `fields`
names what differs in a changed one.

- History (`graphit.mesh.history/v1`), newest first: `{format, scope, system: {id, name},
  version, versions, revisions: [{revision, recorded_at, commit?, latest, retired?, added,
  changed, removed, changes}], next}`. `changes` holds the first 50; `next` is the `before` of
  the next page, or null. Pages hold 20 revisions by default, at most 100.
- Comparison (`graphit.mesh.compare/v1`): `{format, scope, system, version, from, to, changes}`.
  Without `from`, the revision before `to`; without `to`, the latest.
- Search (`graphit.mesh.search/v1`): `{format, scope, query, total, hits: [{system, version,
  part, kind?, identity, target?, name?, text?, current, first, last, removed?}]}`. Every word
  must appear in the entry or its system's name; 50 hits by default, at most 200.

An unknown revision, or a time before the first one, is `mesh_revision_not_found`; a graph at
such a time is empty. `at` and `revision` exclude each other, and `revision` needs a system.

### Resolution

The Broker and the client resolve with the same rules, starting from each system's default
version (`main`, else `master`, else the most recently generated), or from every version.
Nothing is guessed: the file says which system each dependency reaches.

1. A `resource` dependency resolves to its resource node: the server for a named host, or the
   identity scoped to the system for a `local` one.
2. A dependency without a target is `unresolved`, with `to` null.
3. A target equal to the system itself produces no edge.
4. An outside target is `external`, to `external:<id>`.
5. A project target binds the provider document of the pinned version, else its default one.
   The edge is `resolved` when the provider lists an interface of the same kind whose identity
   matches, else `drift`; without a provider document it is `unresolved`, to the project.
   Matching is per kind: `http` methods equal or either `*`, the same number of path segments,
   each equal or either `{}`; `grpc` exact, an unqualified `Service/Method` matching the end of
   a qualified one, or `pkg.Service/*` matching any method; `topic` names equal and brokers
   equal or either the generic `topic`; other kinds exact.
6. The edge id is the hex of the first 16 bytes of SHA-256 over `from.system`, `from.version`,
   `kind`, `identity` and `to.system` (empty when none), each followed by a zero byte. Edges with
   the same id merge their origins and evidence (at most 8).

### Endpoints

| Where | Route |
|---|---|
| Broker, worker push | `PUT /v1/mesh/projects/{project_id}?version=<v>` (document) |
| Broker, reads | `GET /v1/mesh` (graph; `version=default\|all`, `kind=`), `GET /v1/mesh/projects/{project_id}?version=` (system), `GET /v1/mesh/impact?project=&version=&kind=&identity=&depth=`, each with `at=` (and `revision=` where a system is named); `GET /v1/mesh/projects/{project_id}/history?version=&before=&limit=`, `/compare?version=&from=\|at=&to=`, `GET /v1/mesh/search?q=&project=&version=&kind=&limit=` |
| Broker admin | `GET /admin/api/v1/mesh`, `/search`, `/projects/{project_id}`, `/projects/{project_id}/history`, `/projects/{project_id}/compare` |
| Graphit Code UI | `GET /api/mesh`, `/api/mesh/system?project=&version=`, `/api/mesh/impact?…`, `/api/mesh/outage?project=<node id>&depth=`, `/api/mesh/lookup?query=&node=`, each with `at=`; `/api/mesh/history?project=&version=&before=&limit=`, `/api/mesh/compare?project=&version=&revision=\|at=&to_revision=`, `/api/mesh/search?query=` (local resolution, or the Broker's graph when a Broker is configured); local only: `GET /api/mesh/file?project=&version=`, `POST /api/mesh/save` and `/api/mesh/delete` (`{selection: {project_id, project_version}, input}`, saved with the `person` origin) |

## Reads and writes

- MCP and CLI: `graphit_mesh` with operations `lookup`, `file`, `graph`, `system`, `consumers`,
  `providers`, `impact`, `outage`, `drift`, `history`, `compare` and `search`, the reads with `at` or
  `revision` for the past; `graphit_mesh_save` and `graphit_mesh_delete`
  edit `.graphit/mesh.yaml` (sides `provides`, `consumes`, `external`, `alias`, `description`;
  Root agents only; Scout and Tracker read the mesh of the project they run in). A Broker user
  over web MCP reads the Broker's mesh; `file` and writes are local only.
- UI: a Mesh page in both UIs with a graph view (systems, resources, outside systems and
  unmapped projects as nodes, edges coloured by kind and status), filters by kind, status and
  version, a system panel (description, interfaces, dependencies, contracts in use, evidence),
  *what if this changes* (impact) and *what if it goes down* (outage) overlays, and, in the code
  UI on the local mesh, an editor of the project's mesh file with registry-backed target
  picking. Both show the mesh at a past moment, each system's revisions and a search over them. The graph uses Cytoscape.js with an ELK layout; strings are in English and
  Portuguese.
