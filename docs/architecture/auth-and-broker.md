# Auth and Broker

`crates/graphit-auth` owns identities, credentials and permissions. Graphit runs with a **Local**
provider (single user, no external identity) or a **Broker** provider (OIDC identity from a
[Graphit Broker](https://github.com/graphit-labs/graphit-broker), which can also grant shared S3
storage and hosted embeddings/rerank).

## `auth.json`

`<global>/auth.json` holds the installation's provider and its profile, protected by private file
permissions (0600 on
Unix, the user-profile ACL on Windows). Secrets are zeroized in memory. The owning process (the
daemon, or an auth command while no daemon runs) reads the file once into memory; every change is
written atomically and replaces the in-memory copy. Writes are last-write-wins; provider and profile
revisions are still bumped and shown, but no command takes an expected revision.

- **Provider**: `Local` or `Broker {endpoint, mcp_resource}`; embedding and rerank services
  (`local {device}`, `direct {protocol, endpoint, model, …}`, `broker`, `disabled`; a Broker
  provider allows only `broker` or `disabled`); optional `s3 {bucket, region, endpoint, prefix,
  credential source}`.
- **Profile**: the sign-in on that provider. Local profiles hold an MCP key and optional API or
  S3 keys; Broker profiles hold the OIDC tokens (interactive login), an access token without
  refresh (`broker_device`) or a service credential (`broker_service`). Token refresh takes a
  per-profile lock.

**One provider at a time.** The document holds at most one provider and one profile, and the
profile is the active one; decoding refuses anything else. `AuthDocument::add_provider`
replaces whatever is configured (a Broker or a local provider, under any name) with its sign-in.
A local provider is active at once (`activate_local` gives it a profile named after it); a Broker
is active once signed in to. Removing the provider, or signing out of the local one, brings back
the default `local` provider, active; signing out of a Broker leaves it configured with nothing
active, so no local model runs while a Broker is configured. The daemon calls `activate_local`
at start, so a fresh installation runs the local provider without any login.

`graphit provider show|add|update|remove`, `login`, `logout`, `account show` and `refresh` manage
them.

## Broker

1. **Discovery** — `GET <endpoint>/.well-known/openid-configuration`. Besides the standard
   members (scopes come from `scopes_supported`), its `graphit` member carries the client id,
   API audience, redirect path, MCP resources and a `services` map: `storage` (a boolean),
   and `embeddings` (`model`, `space_id`, `dimensions`, `max_batch`, `max_input_bytes`,
   `max_input_tokens`) and `rerank` (`model`, `max_documents`) when configured. Service routes
   are fixed paths. `max_input_bytes` bounds the input bytes of one request and
   `max_input_tokens` is the model's input window, its query/document prefix included. Code
   sends no input longer than 8192 bytes, `max_input_bytes`, or `max_input_tokens` less 64
   tokens for the prefix (a token covers at least one byte): longer texts become deterministic
   line-aligned windows, so the provider never truncates one. Without `max_input_tokens` the
   byte bounds alone apply.
2. **Login** — Authorization Code with PKCE through a loopback redirect (the CLI opens the
   browser), the device flow (`--device`), or a **service credential**
   (`--service-credential-file`): an opaque `gb_sc_…` token an administrator issues to a service
   identity in the Broker console. `GET /v1/identity` checks it once and names the identity
   (`{issuer, subject, username, name, organization, teams, kind, expires_in}`; a service
   credential must answer `kind: "service"`); the profile stores it with the Broker endpoint as
   issuer and `issuer|subject` as subject. It is never refreshed, and the Broker verifies it on
   every call until it expires or is revoked, which suits a long-running server. The web UI uses a
   separate server-side flow.
3. **Verification** — access tokens are JWTs verified locally against the Broker's JWKS. A
   service credential is opaque: the installation's Native principal takes the identity stored at
   sign-in, and the Broker checks the credential on each call.
4. **Services**:

| Service | Use |
|---|---|
| embeddings (`/v1/embeddings`), rerank (`/v1/rerank`) | hosted embedding and rerank, plain OpenAI/Cohere-style bodies |
| storage (`/v1/s3/credentials`) | short-lived S3 credentials per project or per user memory; the answer's `prefix` is the route's base, and records go below it at `v1/projects/<id>/corpora/<module>` or `v1/installations/<id>/users/<namespace>/corpora/memory` |
| project access (`/v1/project/access/authorize`) | per-project authorization: 204 grants, 403 `forbidden` denies |
| presence (`/v1/realtime` WebSocket) | the Now live activity view |
| inventory (`PUT /v1/instances/<id>/inventory`) | publishes this installation's project inventory; 204 confirms |
| agent instructions (`/v1/agent-instructions`) | the deployment's instruction templates, `{templates}` |
| people's AI credentials (`/v1/ai-keys`, `/v1/ai-key-secrets`) | a signed-in person's own AI credentials (API key, subscription token or login file, one per provider), kept encrypted by the Broker |
| identity (`GET /v1/identity`) | who a bearer names; checks a service credential at sign-in |
| usage (`GET /v1/usage/policy`, `POST /v1/usage/events`) | what the Broker keeps of usage, then this installation's hourly usage counts (`graphit-app/src/usage.rs`) |

A service credential reaches every route above except project access (per-user, JWT only): its
service identity needs a Broker grant for what the installation uses (`embeddings`, `rerank`,
`hub`, storage, `presence:read`, `presence:publish`, `ai_keys`).

**Usage.** With a Broker provider the daemon counts, per hour and in memory, its own start and
stop, project registrations and indexing runs, every MCP tool call (by tool and outcome, on the
`/mcp` and role tool servers), web UI calls (`POST /api/...`, by route) and Live search turns and
Answer refinements. Every 5 minutes, and
when it stops, it reads the Broker's usage policy and sends what the policy keeps with the
installation principal's Broker credential, as one report per 5000 counts with a fresh ULID batch
id; on failure the counts stay for the next send, at most 5000 kinds. The policy names the
categories to count and whether counts name a person: a shared server names the person a web
call or Live turn was for (from the caller's Broker identity), and a personal installation's
counts are the signed-in person's. A Broker that answers 404 takes no usage: counting stops and
what was counted is dropped. With the local provider nothing is counted or sent. Counts carry
tool and agent names, never arguments, prompts or content.

**People's AI credentials.** These routes take two credentials at once: this installation's
service credential in `Authorization` (`ServicePurpose::AiKeys`) and the signed-in person's
access token in `X-Graphit-User-Token` (`crates/graphit-auth/src/broker/ai_keys.rs`). A web MCP
connector holds a person's token too, and it alone must not read them. Each credential has a
`kind`: `api_key`, `subscription_token` or `auth_file`. `TaskServer::person` reads them once per
run (`crates/graphit-app/src/ai_keys.rs`). What each agent takes, and where, is declared in
`crates/graphit-hub/src/agents.rs`: `KeySupport::accepts` lists (provider, kind, variable or
login file), `StoredLogin` names a data directory to swap for the person's, and
`server_credential` the variables to drop. `Person::apply` drops the server's AI credentials and
sets the person's; a login file goes through `RunFiles`, a per-run directory (0700, file 0600)
in memory where the system has one, removed at the end after a rewritten file is saved back
(`AiKeys::save`; the person's runs that use a login file hold a per-person lock, so one copy
is in use at a time). When the person saved credentials and the
agent takes none, `Unusable` (`ai_credential_unusable`) refuses the run, the model list and
Answer refinement. A run without a `Person` (local Live, Dream, hooks, roles) keeps the
installation's environment. A server that is not set up (an older Broker, no service
credential, no `ai_keys`) has no credentials; any other failure stops the run. Runs with a
`Person` are also isolated from each other (`crates/graphit-process/src/isolation.rs`).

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
- People's AI credentials: `crates/graphit-auth/src/broker/ai_keys.rs`, applied in `crates/graphit-app/src/ai_keys.rs`.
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

Remote MCP clients present a Broker access token issued for the provider's MCP resource. When the
Broker provider names one, `/mcp` callers without `x-graphit-auth-origin` must send such a
token: otherwise the daemon answers `401` with `WWW-Authenticate: Bearer resource_metadata=…`, and
`/.well-known/oauth-protected-resource[/mcp]` (RFC 9728) names the Broker as the authorization
server (`source_server/mcp_oauth.rs`). Browsers use a `__Host-graphit_session` cookie
from the server-side sign-in, or, in local mode, same-origin loopback requests.

Web sign-in follows the configured Broker while the daemon runs. `ForegroundTasks`
(`foreground_tasks.rs`) holds the web sign-in of the current Broker: its `BrowserAuth` sessions,
the routes serving them and the MCP resource published to the Source
server (`WebAccessSlot`). On each `AuthStore` publication the daemon compares the Broker's name
and provider revision; when they change (a provider replaced, updated or removed) it builds the
new Broker's sign-in, swaps it in and shuts the old one down. Sessions of the old Broker are
then unknown (`401`, cookie cleared) and its MCP tokens fail the new verifier (`401` with a
challenge naming the new Broker). The UI mode (`/api/capabilities`) is read from `auth.json` per
request, so removing the Broker turns the UI local. Signing the installation in or out does not
touch web sessions.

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
When they change (a provider replaced or removed, sign-in, sign-out, `provider update`) it
reselects the models,
republishes them and rescans every project. Each module compares the stored vector identity with
the new space: vectors of another space stop being searched and are re-embedded through the new
provider, compatible ones are kept. Token refreshes do not count as a change.

A Web or Incoming principal is the Broker's: its query embeddings and rerank go to the Broker
with its own token. Web sign-in exists only while a Broker is configured, and it is the
installation's one Broker, so a session searches indexes embedded in its own space; they are
complete once the installation itself is signed in and has embedded them. A shared server signs
in with a service credential so that this holds for good. While the installation is not signed
in, sessions get coverage `none` and lexical results (`docs/guides/ai-models.md`).

## Permissions

`policy.rs` defines the grants:

- roles: `Scout`, `Tracker`, `Scribe`, `Dream`, `Coordinator`;
- permissions such as `Read(module)`, `WriteMemory`, `WriteOwnTask`, `WriteTask`,
  `CoordinateTask`, `InspectGit`, `MutateModule(module)`, plus configuration and external-effect
  permissions. Their numeric codes are stable.

The daemon's `AuthPolicy` lists the permissions of the runtime owner, Local-key callers, the
verified Native owner and the web users of the installation's Broker, whichever Broker it is.

The MCP catalogue maps them to tool needs (`agent_catalog::Need`): task saves need `WriteTask` or
`CoordinateTask`, task notes `WriteOwnTask` or `WriteTask`, memory writes `WriteMemory`, Hub
installs `MutateModule(hub)`. Project scope (`project_id` + version) and user scope (verified
issuer and subject) are separate; project access never implies user access.
