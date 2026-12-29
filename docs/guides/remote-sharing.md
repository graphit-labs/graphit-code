---
title: "Remote sharing"
description: "Share tasks, memory and Hub artifacts through S3 or a Graphit Broker, sign in with SSO, expose HTTP MCP and run a container server."
---

# Remote sharing

Out of the box everything is local. To work as a team you can add:

- **S3 storage** — tasks, project memory and Hub artifacts live in a bucket that several machines
  use directly;
- **Graphit Broker** — a separate server ([graphit-broker](https://github.com/graphit-labs/graphit-broker))
  for sign-in (its own accounts or your company's identity provider), per-project access,
  short-lived S3 credentials and shared embedding/rerank services.

## Providers and accounts

An installation has **one provider** at a time, and it is the active one: the **local** provider
(this machine, optionally with your own S3 bucket or remote model APIs) or **one Broker**. A fresh
installation has the `local` provider, active, with no login. Your **account** is your sign-in on
that provider.

```bash
graphit provider show              # the configured provider
graphit account show               # its sign-in
graphit refresh                    # renew a Broker session
graphit logout
graphit provider remove --yes      # back to the local provider
```

Configuring a provider (`graphit provider add`, `graphit init --broker`) **replaces** the one
configured now, whatever its type, together with its sign-in, and the answer names what it
replaced (`"replaced": "local"`). A Broker replaces the local provider or the previous Broker;
a local provider replaces the Broker. Removing the Broker, or signing out of it and removing
it, makes the local provider active again. While a Broker is configured, the local provider and
local models are not used, even before you sign in. After `graphit provider update` of a
Broker, sign in again; a local provider stays active.

The running daemon follows these changes: when the embedding space changes it re-embeds the
indexes through the new provider in the background
([AI models](ai-models.md#signing-in-signing-out-and-switching-provider)).

## Option 1: your own S3 bucket

```bash
graphit provider add team-s3 --type local \
  --s3-bucket graphit --s3-region us-east-1 --s3-prefix team/payments \
  --s3-credential-source login
graphit login --provider team-s3 --profile me --username me \
  --s3-access-key "$S3_ACCESS_KEY" --s3-secret-key "$S3_SECRET_KEY"
```

`--s3-endpoint` points to MinIO or another S3-compatible store. Instead of keys, use
`--s3-credential-source aws-chain --allow-aws-credential-chain`, or `graphit login … --aws-profile
<name>`. Task and project Memory then read and write the bucket directly; code and docs indexes
stay local (share them through the [Hub](hub.md)). S3 errors are reported, never replaced by local
storage.

## Option 2: Graphit Broker

```bash
graphit provider add company --type broker --broker-endpoint https://broker.example.com
graphit login --provider company --profile work            # opens the browser
graphit login --provider company --profile work --device   # code login without a browser, no refresh
graphit login --provider company --profile server \
  --service-credential-file /etc/graphit/credential        # a server: a Broker service credential
```

`graphit init --broker https://broker.example.com` does the first two steps in one.

You sign in once with the Broker (which may use Entra ID, Okta, Keycloak, Auth0, … behind it). The
Broker decides which projects and Hub catalogs you can read or write, hands out short-lived S3
credentials per project when it offers storage, and serves embedding and rerank (a Broker
provider defaults to `--embedding-mode broker --rerank-mode broker`; the other choice is
`disabled`). Under a Broker no model runs on this machine and nothing falls back to local models.
Identity providers, roles and storage are configured on the Broker.

`graphit sync` (and `init`) also applies the Broker's policies: its agent instruction templates and
its [required Hub artifacts](hub.md#required-artifacts), which every project keeps installed and
cannot remove. Both are cached for when the Broker is unreachable.

With a Broker (0.9.0 or newer) the daemon also reports usage to it every few minutes and when it
stops, for the Broker console's Usage page: its start and stop, the projects it serves and their
indexing, MCP tool calls by tool, web UI calls by route, and Live search turns and Answer
refinements, counted per hour. The Broker's usage settings decide which of these are kept and
whether they name the person; the daemon sends nothing else, and never tool arguments, prompts or
content. An older Broker takes no usage and the daemon stops counting. With the local provider
nothing is counted or sent.

## Web UI with Broker sign-in

With a Broker configured, the web UI signs people in through that Broker, and the Broker's
project-access route decides which projects each person sees.

The UI lists only the projects **registered on the server itself** (`graphit projects list` there),
and of those the ones the person may read. A project that exists only at the Broker, or on someone
else's machine, is not listed: run `graphit init` in a checkout of it on the server. With nothing to
list, because the server has no projects or none is granted, the UI says "No project available"
and does not tell which of the two it is; pages that need no project, such as personal memory, keep
working. Web MCP clients get the same list from `graphit_projects`, empty in that case. A Broker
that cannot be reached is an error with a retry instead.

For a server others reach, set the public HTTPS address:

```bash
graphit config --global set task.browser '{"public_origin":"https://graphit.example.com"}'
graphit daemon restart
```

Browser sessions live in daemon memory; sign in again after a restart. Web sign-in follows the
configured Broker on the running daemon: after `graphit provider add` replaces the Broker (or
`provider update` changes it), sessions and MCP tokens from the old Broker get `401` and the UI
shows its sign-in page, and new sign-ins use the new Broker at once. Removing the Broker turns
the UI to local mode. People can run agents with [their own AI key](#each-persons-ai-key). Fields are in the [key reference](../reference/configuration-keys.md#browser).

## HTTP MCP for remote agents

The daemon serves MCP (streamable HTTP) at `/mcp`. Agents on the same machine use the
`graphit mcp` stdio proxy. An MCP client elsewhere can call `/mcp` with a Local profile's MCP
key (`Authorization: Bearer <key>` and `x-graphit-auth-origin: local`).

### Web MCP clients (Claude, ChatGPT)

Claude custom connectors and ChatGPT connectors run in their vendor's cloud. They need a public
HTTPS URL on port 443, streamable HTTP, and OAuth 2.1 with dynamic client registration; they
cannot send Graphit's own headers. A Graphit server with a Broker provides that:

1. Configure the Broker provider with the public MCP URL ([web UI](#web-ui-with-broker-sign-in)):

   ```bash
   graphit provider add company --type broker \
     --broker-endpoint https://broker.example.com \
     --mcp-resource https://graphit.example.com/mcp
   ```

2. On the Broker, list that URL in `oidc.accepted_resources` and set
   `oidc.dynamic_registration: true` ([Broker authentication](https://github.com/graphit-labs/graphit-broker/blob/main/docs/authentication.md#web-mcp-clients)).
3. Put the daemon behind an HTTPS reverse proxy that keeps the `Host` header. The MCP endpoint
   accepts loopback hosts and the hosts of the `public_origin` and MCP URL.

A request to `/mcp` without `x-graphit-auth-origin` must then carry a Broker access token issued
for that URL. Without one the daemon answers `401` with
`WWW-Authenticate: Bearer resource_metadata="https://graphit.example.com/.well-known/oauth-protected-resource/mcp"`.
That document (RFC 9728, also at `/.well-known/oauth-protected-resource`) names the Broker as
the authorization server; the client reads the Broker's metadata, registers itself, signs the
person in on the Broker's page with PKCE and `resource=https://graphit.example.com/mcp`, and
calls `/mcp` with the token. In Claude, add the URL under *Settings → Connectors → Add custom
connector*; in ChatGPT, under the connector settings in developer mode, with OAuth.

With a web client's token every call runs as the person who signed in, with the project and module
grants the Broker gives them: search, code, Knowledge, Tasks, Memory, Answers, installed Hub
artifacts and the Broker's service mesh, [its history](mesh.md#history) included. Four tools need
the machine itself and answer `unavailable_for_web_agents`: `graphit_git`, `graphit_mesh_save`,
`graphit_mesh_delete` and `graphit_hub_install`.

## Run a shared server in a container

The image `ghcr.io/graphit-labs/graphit-code` runs the daemon with the web UI on port 8080 and
HTTP MCP on port 8081. It holds a release package on Debian 13 with Git 2.56 (native Git hooks need 2.54 or newer)
and runs as UID/GID 10001.

| Path or variable | In the image |
|---|---|
| `/home/graphit/.graphit` (volume) | installation state: config, `auth.json`, indexes, records |
| `/workspace` | working directory; mount repositories below it, writable by UID 10001 |
| `GRAPHIT_AGENT` | `codex`: the agent whose instructions the daemon serves (required) |
| `GRAPHIT_MCP__HOST` / `GRAPHIT_MCP__PORT` | `0.0.0.0` / `8081`: MCP, its OAuth metadata and the CLI |
| `GRAPHIT_UI__PORT` | `8080`: the web UI, `/auth` and the browser API (`GRAPHIT_UI__HOST` defaults to the MCP host) |
| `GRAPHIT_MODULES__AGENT` | `false` (no agent CLI in the image) |
| `GRAPHIT_MODULES__DREAM` | `false` |
| `GRAPHIT_TASK__BROWSER` | unset; web sign-in settings such as `public_origin` |

Any other configuration key works as a `GRAPHIT_*` variable
([keys](../reference/configuration-keys.md)). The container runs
`graphit --non-interactive daemon --managed`; a command given to `docker run` runs instead, so
one-off commands use the same image and volume.

People sign in to the web UI through the Broker, and their requests run with their own tokens and
project grants. The server is signed in to the same Broker with a **service credential**, so it
stays signed in: its indexes are embedded through the Broker, in the Broker's space, and every
web or MCP user who signs in gets full semantic search over them (`semantic` coverage
`complete`). Browser and device sign-ins do not suit a server: their access tokens expire after
the Broker's `oidc.access_ttl` (`--device` has no refresh at all).

**The service credential.** In the Broker console, under **People & services**, create a service
identity for the server (for example `graphit-server`) and issue it a token. Give it one grant on
all projects (`*`) with what the server uses: `embeddings` and `rerank`, `hub`, the storage
capabilities with the operations it needs, `presence:read` and `presence:publish`, and `ai_keys`
so people can save [their own AI key](#each-persons-ai-key). The token
(`gb_sc_…`) lasts until it expires (90 days by default) or is revoked; to rotate it, issue a new
one and run the login again.

```bash
docker volume create graphit-data
printf %s "$SERVER_TOKEN" > /srv/graphit/credential && chmod 0600 /srv/graphit/credential
# 1. The Broker provider and the server's sign-in
docker run --rm -v graphit-data:/home/graphit/.graphit ghcr.io/graphit-labs/graphit-code:latest \
  graphit --non-interactive provider add company --type broker \
  --broker-endpoint https://broker.example.com --mcp-resource https://graphit.example.com/mcp
docker run --rm -v graphit-data:/home/graphit/.graphit -v /srv/graphit/credential:/run/secrets/credential:ro \
  ghcr.io/graphit-labs/graphit-code:latest graphit --non-interactive login --provider company \
  --profile company --service-credential-file /run/secrets/credential
# 2. The daemon, with Broker sign-in for the web UI
docker run -d --name graphit --restart unless-stopped -p 127.0.0.1:8080:8080 -p 127.0.0.1:8081:8081 \
  -v graphit-data:/home/graphit/.graphit -v /srv/repos:/workspace \
  -e GRAPHIT_TASK__BROWSER='{"public_origin":"https://graphit.example.com"}' \
  ghcr.io/graphit-labs/graphit-code:latest
# 3. Index a repository mounted under /workspace (owned by UID 10001)
docker exec -w /workspace/payments graphit graphit --non-interactive init
```

The Broker must accept `https://broker.example.com/v1` (web UI sign-in) and the MCP URL in
`oidc.accepted_resources`, with `oidc.dynamic_registration: true`, and people need grants for
the projects (the console's **Access**). Until step 3 registers a project, the web UI shows "No
project available". With Broker storage, their Task and Memory records
live in the Broker's bucket under `v1/projects/<id>/corpora/`.

- **TLS**: publish the ports on loopback and put a reverse proxy with a certificate in front
  (Caddy, nginx, a cloud load balancer). Send `/mcp`, `/mcp/*` and `/.well-known/*` to 8081 and
  everything else to 8080; the CLI's `/admin/*` routes need not be public. Keep the `Host` header
  and do not buffer responses (`/mcp` and `/api/live` stream). Web MCP clients and Broker sign-in
  need the public HTTPS URL. Each port can also get its own host name, firewall rule or load
  balancer.
- **Startup scripts**: executables in `/docker-entrypoint.d` run in name order before the
  daemon; a failing script stops startup.
- **Health and shutdown**: both ports answer `/healthz` (liveness: 200 while the process
  answers) and `/readyz` (readiness: 200 while the daemon admits work, 503 once it stops), without
  credentials and whatever the `Host`. The image's own health check runs `graphit daemon status`;
  `docker stop --time 15 graphit` stops it cleanly. In Kubernetes:

  ```yaml
  ports: [{name: ui, containerPort: 8080}, {name: mcp, containerPort: 8081}]
  livenessProbe: {httpGet: {path: /healthz, port: mcp}, periodSeconds: 10}
  readinessProbe: {httpGet: {path: /readyz, port: mcp}, periodSeconds: 5}
  ```

  State stays in the volume, project data in each repository's `.graphit/`; web sign-ins end
  with the process.
- **GPU**: the image has the Vulkan loader; pass the GPU with its Vulkan driver (NVIDIA:
  `--gpus all -e NVIDIA_DRIVER_CAPABILITIES=compute,graphics`; Mesa drivers: `--device /dev/dri`
  in a derived image with `mesa-vulkan-drivers`) and set `vulkan` on the provider
  ([AI models](ai-models.md)).
- **Agents inside the container**: a derived image with the agent CLI and
  `GRAPHIT_MODULES__AGENT=true`. A key in the container's environment (`ANTHROPIC_API_KEY`,
  `OPENAI_API_KEY`, …) is shared by everyone and optional: see below.
- **Build locally**: [release packaging](../development/native-runtime-packaging.md#container-image).

### Each person's AI key

On a shared server, each person who signs in through the Broker can save their own AI
credential in the web UI: account menu → **AI keys** (also linked next to the model in Live
search). It can be a provider API key or the credential of their own agent subscription, so a
Claude, ChatGPT, GitHub Copilot or other plan works without a pay-per-use API account. From then
on every agent run made for them uses it: Live search, Answer refinement and the list of models.
It always wins over the credentials in the container's environment, which may not exist; nobody
else's runs use it. Removing it goes back to the server's.

**Kinds.** Each saved credential is one of three kinds, one per provider:

| Kind | What it is | Agents that take it |
|---|---|---|
| API key | a provider's pay-per-use key | Claude Code (Anthropic), Codex (OpenAI), OpenCode and Kilo (any provider they support), Mistral Vibe, JetBrains Junie |
| Subscription token | a long-lived token of the person's own plan | Claude Code: `claude setup-token` (`CLAUDE_CODE_OAUTH_TOKEN`); Codex: a ChatGPT Business or Enterprise access token (`CODEX_ACCESS_TOKEN`); Copilot CLI: a fine-grained GitHub token with the Copilot Requests permission (`COPILOT_GITHUB_TOKEN`); Kiro (`KIRO_API_KEY`); Factory Droid (`FACTORY_API_KEY`); Devin for Terminal (`WINDSURF_API_KEY`); Mistral Vibe (a Vibe CLI key from Le Chat); Amp (`AMP_API_KEY`); Qoder (`QODER_PERSONAL_ACCESS_TOKEN`) |
| Login file | the file an agent writes when you sign in | Codex: the `auth.json` of `codex login` with ChatGPT; Auggie: the JSON `auggie token print` shows |

The dialog lists only what the configured agent or another supported agent documents for a
headless run, with how to get each one. Agents with no documented headless subscription login
(Cursor, Antigravity, Gemini CLI, Qwen Code, Kimi Code, Grok, Cline, goose, Pi, Hermes,
CodeBuddy, Zed, Warp, Crush, JetBrains AI Assistant) take API keys only, or none. Using a Claude
subscription token on a server you run for others is subject to Anthropic's terms for Claude
Code, which the dialog points out.

**Setup.** Graphit Broker 0.10.0 or newer, the server signed in with a service credential, and
`ai_keys` in its service identity's grant. Until then the dialog says what is missing and everyone
keeps using the server's credentials. Web Live search itself is off until the server's browser
settings turn it on:
`GRAPHIT_TASK__BROWSER='{"public_origin":"https://graphit.example.com","live_search":true}'`.

**Where it is kept.** On the Broker, in its database, encrypted with AES-256-GCM under a key
derived from the Broker's `auth.pepper` and bound to that person and provider. Reading it takes
two credentials together: the server's service credential and the person's own signed-in token.
The browser sends it once and only gets its kind and last 4 characters back (for a login file,
the last 4 characters of its SHA-256). This server asks for it when a run starts and holds it in
memory. A variable goes to that one agent process; a login file is written, mode 0600, to a
directory made for that run alone (under `$XDG_RUNTIME_DIR` or `/dev/shm`, which live in
memory, else the temporary directory) and deleted when the run ends. An agent that refreshes its
login (Codex rotates the refresh token) gets the new file saved back to the Broker first, and the
person's runs that use a login file take turns. Agent output that repeats a credential is masked.

**What the run gets.** When the person has a credential the configured agent can use, the agent
process gets none of the server's AI credentials: no `*_API_KEY` of any provider, no
`CLAUDE_CODE_OAUTH_TOKEN`, `CODEX_ACCESS_TOKEN`, GitHub or Copilot token, no `AWS_*`, no Bedrock
or Vertex settings, and agents that keep a sign-in on disk (Kiro, OpenCode) see the person's
own data directory instead of the server's. Addresses such as `ANTHROPIC_BASE_URL` stay, so a
company gateway still applies, and it then receives people's credentials. With a subscription,
the model list is the one that subscription allows. If the person saved credentials and the
configured agent can use none of them, the run is refused with a message that names the agent
and what it takes; it never falls back to the server's. If the Broker cannot answer, the run
fails and says so.

Agent processes run apart from each other with Landlock where the kernel has it: a run cannot
write into another run's directory. Landlock here does not restrict reads, so the per-run
directory's mode (only the server's user) and its short life are what keep a login file to its
run; treat everyone who can run code as the server's user as able to read it.

| Agent | Keys it takes |
|---|---|
| Claude Code | Anthropic |
| Codex | OpenAI |
| OpenCode, Kilo, goose | Anthropic, OpenAI, Google Gemini, OpenRouter, Mistral, Groq, xAI, DeepSeek |
| Copilot | a GitHub token with Copilot access |
| Vibe | Mistral |
| Amp, Qoder, Devin | their own |
| Others | none: their stored sign-in wins over a key, or they take none this way |

With OpenCode, a person with a key has their own session store on the server, so a conversation
started before saving or removing a key cannot be continued: start a new one. goose also needs its
provider and model set on the server (`GOOSE_PROVIDER`, `GOOSE_MODEL`).

**Separating people on one server.** All agents run as the same system user. On Linux 6.12 or
newer each person's run starts in its own Landlock domain, so it cannot read the environment of
another run or of the daemon. Linux 5.19 to 6.11 does the same for every agent except Codex. On
older kernels (Fargate's 5.10, for example), macOS and Windows there is no such separation: the
daemon logs a warning on the first run, and an agent talked into reading `/proc` could see the key
of a run going on at that moment. Whoever administers the server or the Broker can always get at
the keys that pass through it.

### Run a shared server with Docker Compose

[`docker/server`](../../docker/server) runs Graphit Code, the Graphit Broker and MinIO (S3 with
STS) behind Caddy, which gets certificates from Let's Encrypt. Inside the network the three public
names resolve to Caddy, so every service uses the same HTTPS URLs as the people and web clients
outside. You need three DNS names pointing at the server, ports 80 and 443 open, Docker Compose
2.17 or newer (MinIO is built from its pinned source release, since MinIO no longer publishes
images) and `openssl` on the host.

```bash
cd docker/server
cp .env.example .env            # fill in the names and secrets
set -a; . ./.env; set +a
# Broker: its config, a signing key and the first administrator
openssl genpkey -algorithm ed25519 -outform DER -out broker/signing.pk8
mkdir -p repos && sudo chown -R 10001:10001 broker repos && sudo chmod 0700 broker
docker compose run --rm -T broker check-config
docker compose run --rm -T broker bootstrap-admin < first-admin-password
docker compose up -d caddy minio broker
# MinIO: the bucket and the account the Broker issues STS credentials from
docker compose exec -T minio sh -c 'mc alias set local http://127.0.0.1:9000 "$MINIO_ROOT_USER" "$MINIO_ROOT_PASSWORD" &&
  mc mb --ignore-existing local/graphit &&
  printf %s "{\"Version\":\"2012-10-17\",\"Statement\":[{\"Effect\":\"Allow\",\"Action\":[\"s3:*\"],\"Resource\":[\"arn:aws:s3:::graphit\",\"arn:aws:s3:::graphit/*\"]}]}" > /tmp/p.json &&
  mc admin policy create local graphit-broker /tmp/p.json'
docker compose exec -T minio mc admin user add local "$S3_BROKER_ACCESS_KEY" "$S3_BROKER_SECRET_KEY"
docker compose exec -T minio mc admin policy attach local graphit-broker --user "$S3_BROKER_ACCESS_KEY"
```

Then sign in at `https://$BROKER_HOST/admin/` with `admin` (change the password, enroll TOTP)
and give people access to projects in **Access**. Create the server's service identity and its
grant there ([the service credential](#run-a-shared-server-in-a-container)) and save its token
as `server/credential`. Configure Graphit Code through the compose service, which signs in with
that file (the `graphit-credential` secret), start it and index the repositories under `repos/`:

```bash
mkdir -p server && printf %s "$SERVER_TOKEN" > server/credential   # gb_sc_… from the console
sudo chown -R 10001:10001 server && sudo chmod 0600 server/credential
docker compose run --rm -T graphit graphit --non-interactive provider add company \
  --type broker --broker-endpoint "https://$BROKER_HOST" --mcp-resource "https://$CODE_HOST/mcp"
docker compose run --rm -T graphit graphit --non-interactive login --provider company \
  --profile company --service-credential-file /run/secrets/graphit-credential
docker compose up -d graphit
docker compose exec -T -w /workspace/payments graphit graphit --non-interactive init
```

To rotate the token, replace `server/credential` and run the `login` line again
(`docker compose exec -T graphit graphit …` while the service runs).

The web UI is at `https://$CODE_HOST/`, the Broker console at `https://$BROKER_HOST/admin/` and
the MCP URL for web clients is `https://$CODE_HOST/mcp`. Caddy sends `/mcp` and `/.well-known/*`
to the MCP port (8081) and everything else to the web UI's port (8080); the CLI's `/admin/*`
routes are not published.

The stack also has a `graphit-worker` service that indexes the repositories registered in the
Broker console and publishes every branch to the Hub; the `graphit` service never runs those
jobs (`GRAPHIT_INDEXING__RUN_JOBS=false`). Set it up with
[Repository indexing workers](indexing-workers.md#with-docker-compose). The Broker's SQLite database, key and
config stay in `broker/`; Graphit Code and MinIO state in named volumes.
