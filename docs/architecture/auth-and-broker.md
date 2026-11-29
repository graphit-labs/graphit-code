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

1. **Discovery** — `GET <endpoint>/.well-known/graphit-broker` (issuer, client id, scopes, MCP
   resources and a `services` map), then the issuer's OpenID configuration.
2. **Login** — Authorization Code with PKCE through a loopback redirect (the CLI opens the
   browser), or the device flow (`--device`). The web UI uses a separate server-side flow.
3. **Verification** — access tokens are JWTs verified locally against the Broker's JWKS.
4. **Services**:

| Service | Use |
|---|---|
| `embeddings`, `rerank` | hosted embedding and rerank |
| `s3_credentials` | short-lived S3 credentials per project or per user memory |
| project access (`/v1/project/access/authorize`) | per-project authorization |
| presence (WebSocket) | the Now live activity view |
| inventory | this installation's project inventory |

The Broker authorizes; it does not proxy record data. Clients open S3 datasets directly with the
credentials it issues.

### Client view of the wire

graphit-code shares no code with the Broker. Each side keeps its own structs for the JSON it
exchanges, and the JSON shape is the contract. graphit-code's view lives next to its clients:

- Now snapshot data relayed by presence: `crates/graphit-daemon/src/broker_wire.rs`
  (`NowSnapshotData` with its task, session, memory and Knowledge sections). Decoding rejects
  unknown fields and sections whose availability, counts and error disagree.
- Presence envelopes (`subscribe`, `welcome`, `snapshot`, `error`):
  `crates/graphit-daemon/src/now_subscription.rs` and `now_publisher.rs`.
- Inventory (`GET`/`PUT /v1/instances/<id>/inventory`): `crates/graphit-daemon/src/broker_inventory.rs`.
- Discovery, JWKS, OAuth, project access and S3 credentials: `crates/graphit-auth/src/broker*`.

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

Remote MCP clients present a Broker access token. Browsers use a `__Host-graphit_session` cookie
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
