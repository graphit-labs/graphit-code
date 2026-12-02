# Auth and Broker

`crates/graphit-auth` owns identities, credentials and permissions. Graphit runs with a **Local**
provider (single user, no external identity) or a **Broker** provider (OIDC identity from a
[Graphit Broker](https://github.com/graphit-labs/graphit-broker), which can also grant shared S3
storage and hosted embeddings/rerank).

## `auth.json`

`<global>/auth.json` holds providers and profiles, protected by private file permissions (0600 on
Unix, the user-profile ACL on Windows). Secrets are zeroized in memory. The owning process (the
daemon, or an auth command while no daemon runs) reads the file once into memory; every change is
written atomically and replaces the in-memory copy. Writes are last-write-wins; provider and profile
revisions are still bumped and shown, but no command takes an expected revision.

- **Provider**: `Local` or `Broker {endpoint, mcp_resource}`; embedding and rerank services
  (`local {device}`, `direct {protocol, endpoint, model, …}`, `broker`, `disabled`; a Broker
  provider allows only `broker` or `disabled`); optional `s3 {bucket, region, endpoint, prefix,
  credential source}`.
- **Profile**: a login on one provider. Local profiles hold an MCP key and optional API or S3
  keys; Broker profiles hold the OIDC tokens. Token refresh takes a per-profile lock.

`graphit provider`, `login`, `logout`, `account` and `refresh` manage them.

## Broker

1. **Discovery** — `GET <endpoint>/.well-known/openid-configuration`. Besides the standard
   members (scopes come from `scopes_supported`), its `graphit` member carries the client id,
   API audience, redirect path, MCP resources and a `services` map: `storage` (a boolean),
   and `embeddings` (`model`, `space_id`, `dimensions`, `max_batch`, `max_input_bytes`) and
   `rerank` (`model`, `max_documents`) when configured. Service routes are fixed paths.
2. **Login** — Authorization Code with PKCE through a loopback redirect (the CLI opens the
   browser), or the device flow (`--device`). The web UI uses a separate server-side flow.
3. **Verification** — access tokens are JWTs verified locally against the Broker's JWKS.
4. **Services**:

| Service | Use |
|---|---|
| embeddings (`/v1/embeddings`), rerank (`/v1/rerank`) | hosted embedding and rerank, plain OpenAI/Cohere-style bodies |
| storage (`/v1/s3/credentials`) | short-lived S3 credentials per project or per user memory; the answer's `prefix` is the route's base, and records go below it at `v1/projects/<id>/corpora/<module>` or `v1/installations/<id>/users/<namespace>/corpora/memory` |
| project access (`/v1/project/access/authorize`) | per-project authorization: 204 grants, 403 `forbidden` denies |
| presence (`/v1/realtime` WebSocket) | the Now live activity view |
| inventory (`PUT /v1/instances/<id>/inventory`) | publishes this installation's project inventory; 204 confirms |
| agent instructions (`/v1/agent-instructions`) | the deployment's instruction templates, `{templates}` |

**Embedding space.** `space_id` is the lowercase hex SHA-256 the client already uses as its
vector id (`crates/graphit-app/src/embedding_metadata.rs`, over the model, model revision, recipe
and dimensions), so vectors indexed before it existed stay valid. Every embeddings response
carries `x-graphit-space-id`; a value other than discovery's fails the batch with `SpaceChanged`
(a model swap in the middle of indexing).

**Errors.** Non-OAuth routes answer `{"error":{"code","message"}}`; the status only mirrors the
kind (401, 403, 404, 409, 400, 503, 500). Clients decide on `code`.

**Presence liveness** is WebSocket ping/pong only. `welcome` is `{"type":"welcome"}`; the
Broker pings, and the client answers while it reads. A publisher re-sends its observation on
its own fixed cadence.

The Broker authorizes; it does not proxy record data. Clients open S3 datasets directly with the
credentials it issues.

### Client view of the wire

graphit-code shares no code with the Broker. Each side keeps its own structs for the JSON it
exchanges, and the JSON shape is the contract. graphit-code's view lives next to its clients:

- Now snapshot data relayed by presence: `crates/graphit-daemon/src/broker_wire.rs`
  (`NowSnapshotData` with its task, session, memory and Knowledge sections). Decoding rejects
  unknown fields and sections whose availability, counts and error disagree.
- Presence envelopes (`subscribe`, `publish`, `welcome`, `snapshot`, `error`):
  `crates/graphit-daemon/src/now_subscription.rs` and `now_publisher.rs`.
- Inventory (`PUT /v1/instances/<id>/inventory`): `crates/graphit-daemon/src/broker_inventory.rs`.
- Discovery, JWKS, OAuth and project access: `crates/graphit-auth/src/broker*`.
- Embeddings and rerank: `crates/graphit-ai/src/graphit_embedding.rs` and `graphit_rerank.rs`.
- S3 credentials: `crates/graphit-app/src/native_storage_credentials.rs`; Hub catalog:
  `crates/graphit-app/src/remote_hub_catalog.rs`; instruction templates:
  `crates/graphit-app/src/instruction_overrides.rs` (a cache of an older shape counts as none).

Tests exercise these clients against in-process fakes of the endpoints above, not against a
running Broker.

## Request authentication

Every programmatic request to the daemon carries `Authorization: Bearer <token>` and one
`x-graphit-auth-origin` header:

| Origin | Token | Used by |
|---|---|---|
| `runtime` | the daemon key in `<global>/daemon/mcp.key` (created at start, removed at stop) | the CLI and `graphit mcp` on the same machine |
| `local` | the active Local profile's MCP key | MCP clients given that key, e.g. a containerized daemon |
| `role` | an opaque `gr1_…` bearer minted for one helper-agent run | `graphit mcp --role` |

Remote MCP clients present a Broker access token issued for the provider's MCP resource. When a
`task.browser` provider names one, `/mcp` callers without `x-graphit-auth-origin` must send such a
token: otherwise the daemon answers `401` with `WWW-Authenticate: Bearer resource_metadata=…`, and
`/.well-known/oauth-protected-resource[/mcp]` (RFC 9728) names the Broker as the authorization
server (`source_server/mcp_oauth.rs`). Browsers use a `__Host-graphit_session` cookie
from the server-side sign-in, or, in local mode, same-origin loopback requests.

Every caller becomes one `Principal` (`principal.rs`): its kind (runtime, local, native, role, web
or incoming), its permissions, its actor id, and optionally the project and USER namespace it acts
in. Handlers check it once with `authorize(&principal, permission)` before the operation; stores
receive the principal and read the project, USER scope or remote record storage from it. Web and
Incoming users get a project only after the Broker's project-access endpoint allows it.

Role credentials (`issuer.rs`) are minted by a parent holding `ManageAccessGrants`, for one run
and one project, with a subset of the role's and the parent's permissions. They are kept only as a
hash in memory, expire, and die with the run.

Services (embedding, rerank, Hub, presence, inventory, record storage) are chosen from the cached
auth.json for each principal (`services.rs`): the active provider and profile for the installation
owner and roles, the user's own Broker provider and token for Web and Incoming users.
`RoleIssuer::service` is the one place embedding and rerank pick where they run: under a Broker
provider or a Broker session the binding is always the Broker (or the service is disabled), never
local or direct models, and there is no fallback.

### Embedding space: installation and sessions

Indexes belong to the installation and have one embedding space, the one of the installation's
active profile; background indexing always runs as the installation principal. `AuthStore`
counts its applied publications (`subscribe`), and the daemon compares the active profile,
provider and provider revision after each one (`embedding_selection` in `foreground_source.rs`).
When they change (sign-in, sign-out, `account use`, `provider update`) it reselects the models,
republishes them and rescans every project. Each module compares the stored vector identity with
the new space: vectors of another space stop being searched and are re-embedded through the new
provider, compatible ones are kept. Token refreshes do not count as a change.

A Web or Incoming principal is the Broker's: its query embeddings and rerank go to its own Broker
with its own token. It searches the installation's indexes, so its results are complete when the
installation is signed in to the same Broker (the same `space_id`). An installation on another
provider is not switched by a web sign-in: background re-embedding needs a credential that lives
as long as the installation, and several users of several Brokers would contend for one index.
Such a session gets coverage `none` and lexical results instead (`docs/guides/ai-models.md`).

## Permissions

`policy.rs` defines the grants:

- roles: `Scout`, `Tracker`, `Scribe`, `Dream`, `Coordinator`;
- permissions such as `Read(module)`, `WriteMemory`, `WriteOwnTask`, `WriteTask`,
  `CoordinateTask`, `InspectGit`, `MutateModule(module)`, plus configuration and external-effect
  permissions. Their numeric codes are stable.

The daemon's `AuthPolicy` lists the permissions of the runtime owner, Local-key callers, the
verified Native owner and each Broker provider's web users.

The MCP catalogue maps them to tool needs (`agent_catalog::Need`): task saves need `WriteTask` or
`CoordinateTask`, task notes `WriteOwnTask` or `WriteTask`, memory writes `WriteMemory`, Hub
installs `MutateModule(hub)`. Project scope (`project_id` + version) and user scope (verified
issuer and subject) are separate; project access never implies user access.
