# Auth and Broker

`crates/graphit-auth` owns identities, credentials and permissions. Graphit runs either with a
**Local** provider (single user, no external identity) or a **Broker** provider (OIDC identity
from a [Graphit Broker](https://github.com/graphit-labs/graphit-broker) deployment, which can also
grant shared S3 storage and hosted embeddings/rerank).

## `auth.json`

`<global>/auth.json` (lock `.auth.json.lock`), plaintext JSON protected by private file
permissions (0600 on Unix; the user-profile ACL on Windows); secrets are held as `SecretString`/zeroized buffers in
memory. Written through `private_document` with a byte compare-and-swap.

```text
{ format: "rust-auth-v1", epoch: 1, document_revision, active_profile,
  providers: [ProviderConfig], profiles: [Profile], web_hub_administrators: [...] }
```

**ProviderConfig**

- `kind`: `Local { allow_aws_credential_chain, broker? }` or
  `Broker { endpoint, mcp_resource, allow_anonymous }`.
- `embedding`, `rerank`: `Local{device: auto|cpu|cuda|metal}` | `Direct{protocol, endpoint,
  model, dimensions, ...}` | `Broker` | `Disabled`. A Broker provider allows only `Broker` or
  `Disabled`.
- `s3`: `{bucket, region, endpoint, prefix, source: LocalCredentials | AwsChain | BrokerScope}`.

**Profile credentials**

- Local: `mcp_key`, optional `broker_key`, `embedding_api_key`, `rerank_api_key`, static S3
  credentials or an AWS profile.
- Broker: `issuer`, `subject`, OIDC tokens (`access_token`, `refresh_token`, `id_token`,
  `expires_at`). Device-flow profiles store access-only tokens.

Profiles are managed by `NativeProfileManager` (`profile_manager/`): add/update/remove
providers, activate, login, logout. Token refresh (`broker_refresh.rs`) takes a per-profile lock
(`.auth-refresh-<sha256>.lock`) and records a `refresh_uncertain` marker before the token request
so a crash mid-refresh is detectable.

## Broker integration

`broker.rs`, `broker/`:

1. **Discovery** — `GET <endpoint>/.well-known/graphit-broker` (`version "1"`, `issuer`,
   OIDC client id, scopes, audiences, MCP resources, redirect path, and a `services` map), then
   the issuer's `/.well-known/openid-configuration` (authorization code + refresh, PKCE `S256`,
   public client, `EdDSA` tokens).
2. **Login** — Authorization Code + PKCE through a loopback redirect listener
   (`broker_login/interactive_login.rs`; the CLI opens the browser), or RFC 8628 device flow
   (`broker/oauth/device.rs`). Browser sessions use a separate server-side Web OAuth flow.
3. **Verification** — access tokens are JWTs verified locally with the Broker's JWKS
   (`jsonwebtoken`, EdDSA). Purposes: `IncomingMcp`, `NativeId`, `NativeAccess`, `WebId`,
   `WebAccess`. The daemon caches one verifier per provider (`broker_verifiers.rs`).
4. **Services** discovered from the Broker:

| Service | Protocol | Use |
|---|---|---|
| `embeddings` | `graphit-embeddings-v1` | hosted embeddings |
| `rerank` | `graphit-rerank-v1` | hosted rerank |
| `s3_credentials` | `graphit-s3-credentials-v3` (`POST /v1/s3/credentials`) | short-lived S3 credentials, body `{"scope":"project","project_id","module"}` or `{"scope":"user","module":"memory","installation_id"}` |
| project access | `POST /v1/project/access/authorize` | per-project authorization |
| presence | `<presence>/v1/realtime` (WebSocket) | Now snapshots |
| inventory | `/v1/instances/<id>/inventory` | installation inventory |

The Broker authorizes; it does not proxy record data. Clients open S3 datasets directly with the
issued credentials (`graphit-app/src/native_storage_credentials.rs` builds the `object_store`
client).

The Broker repository is pinned in the root `Cargo.toml` (`broker-*` crates at a fixed rev). Only
`broker-now-wire` is a runtime dependency (Now snapshot types); `broker-presence`,
`broker-control` and `broker-security` are dev-dependencies for joint tests.

## Request authentication in the daemon

Every programmatic request carries `Authorization: Bearer <token>` and one
`x-graphit-auth-origin` header:

| Origin | Token | Who uses it |
|---|---|---|
| `runtime` | the daemon runtime key from `<global>/daemon/mcp.key` (compared by SHA-256) | the CLI and the `graphit mcp` proxy on the same machine |
| `local` | the active Local profile's `mcp_key` (bound to provider/profile identity and revisions) | MCP clients configured with that key, e.g. a containerized daemon |
| `role` | `gr1_` + base64url(32 random bytes), plus `x-graphit-role-reference` | managed role runs (`graphit mcp --role`) |

Broker-authenticated MCP clients present a Broker access token, verified against the JWKS.
Browsers use `__Host-graphit_session` cookies issued by the server-side OAuth flow
(`browser_auth.rs`, routes `/auth/{providers,login,callback,session,logout}`), or, in local mode,
same-origin loopback requests (see [UI](ui.md#browser-modes)).

### Role credentials

`issuer.rs` (`RoleIssuer`) mints opaque role bearers for managed role runs. Only their SHA-256 is
kept, in memory. A run is started from a parent credential (runtime or local), and the issued
token carries the role's grant; it can be refreshed, delegated or revoked and dies with the run.
These are not JWTs.

## Permissions

`policy.rs` defines the vocabulary used by grants:

- Roles: `Scout`, `Tracker`, `Scribe`, `Dream`, `Coordinator`.
- Permissions: `Read(Module)`, `WriteMemory`, `WriteFencedMemory`, `WriteOwnTask`, `WriteTask`,
  `CoordinateTask`, `Delegate`, `InspectGit`, `MutateModule`, `ReadUser`, `MutateUser`,
  `Configure`, `ManageAuthProfiles`, `ManageAccessGrants`, `ManageCache`, and
  `External(NativeLaunch | HookExecution | RemoteRequest | PublishedFilesystem)`.

`scope.rs` separates the installation realm, PROJECT scope (`project_id` + version) and USER
scope (verified issuer/subject → USER namespace key). PROJECT access never implies USER access.
Admission types for each store (`issuer/records.rs`, `user_records.rs`, `record_storage.rs`,
`imported_ast.rs`, `imported_knowledge.rs`, `installed_hub.rs`) turn a verified credential into
the concrete store handle a request may use.
