---
title: "Remote sharing"
description: "Share tasks, memory and Hub artifacts through S3 or a Graphit Broker, sign in with SSO, expose HTTP MCP and run a container server."
---

# Remote sharing

Out of the box everything is local. To work as a team you can add:

- **S3 storage** — tasks, project memory and Hub artifacts live in a bucket that several machines
  use directly;
- **Graphit Broker** — a separate server ([graphit-broker](https://github.com/graphit-labs/graphit-broker))
  that provides sign-in (its own accounts or your company's identity provider), per-project
  access control, short-lived S3 credentials, and shared embedding/rerank services.

## Providers and accounts

A **provider** describes where you connect (local, S3, Broker). An **account profile** is your
login on a provider. A fresh installation has a `local` provider and needs no login.

```bash
graphit provider list
graphit provider show <name>
graphit account list
graphit account use <profile>      # switch the active profile
graphit refresh                    # renew a Broker session
graphit logout --profile <profile>
```

After `graphit provider update`, log in again. Restart the daemon after switching between local
and Broker accounts.

## Option 1: your own S3 bucket

```bash
graphit provider add team-s3 --type local \
  --s3-bucket graphit --s3-region us-east-1 --s3-prefix team/payments \
  --s3-credential-source login
graphit login --provider team-s3 --profile me --username me \
  --s3-access-key "$S3_ACCESS_KEY" --s3-secret-key "$S3_SECRET_KEY"
```

`--s3-endpoint` points to MinIO or another S3-compatible store. Instead of keys, use
`--s3-credential-source aws-chain --allow-aws-credential-chain` to use your AWS environment, or
`graphit login … --aws-profile <name>`.

With S3 configured, Task and project Memory read and write the bucket directly, so every machine
with access sees the same records. Code and docs indexes stay local; share them through the
[Hub](hub.md) if needed. User memory is stored under your own user path.

## Option 2: Graphit Broker

```bash
graphit provider add company --type broker --broker-endpoint https://broker.example.com
graphit login --provider company --profile work        # opens the browser
graphit login --provider company --profile work --device   # code-based login without a browser
```

With a Broker account:

- you sign in once with the Broker (which may use Entra ID, Okta, Keycloak, Auth0, … behind it);
- the Broker decides which projects and Hub catalogs you can read or write;
- when the Broker offers storage, Graphit receives short-lived S3 credentials per project, kept in
  memory only; otherwise data stays local;
- embedding and rerank can be served by the Broker (`--embedding-mode broker --rerank-mode broker`).

Identity provider setup, roles and storage routes are configured on the Broker, not in Graphit
Code.

## Web UI with Broker sign-in

When the active account is a Broker account, `graphit ui` uses Broker sign-in automatically.
For a server reachable by others, configure the browser explicitly with its public HTTPS address:

```bash
graphit config --global set task.browser \
  '{"providers":["company"],"project_endpoint":"https://broker.example.com/v1/project/access/authorize","public_origin":"https://graphit.example.com"}'
graphit daemon restart
```

Browser sessions are held in daemon memory; after a restart, sign in again. Fields are listed in
the [key reference](../reference/configuration-keys.md#browser).

## HTTP MCP for remote agents

The daemon serves MCP at `/mcp`. To let remote agents connect, register the public MCP URL with
the Broker and the provider:

```bash
graphit provider add company --type broker \
  --broker-endpoint https://broker.example.com \
  --mcp-resource https://graphit.example.com/mcp
```

MCP clients that support OAuth discover the Broker from the endpoint, sign the user in and send
their token; each request runs with that user's permissions. Put the daemon behind HTTPS.

## Run a shared server in a container

```bash
docker volume create graphit-global
docker run -d --name graphit -p 127.0.0.1:8081:8081 \
  -v graphit-global:/home/graphit/.graphit \
  ghcr.io/graphit-labs/graphit-code:latest
```

The container runs the daemon in the foreground with MCP and the web UI on port 8081, as user
UID/GID 10001 (volumes must be writable by that user).

| Variable | Default in the image |
|---|---|
| `GRAPHIT_GLOBAL_DIR` | `/home/graphit/.graphit` |
| `GRAPHIT_AGENT` | `codex` |
| `GRAPHIT_MCP__HOST` / `GRAPHIT_MCP__PORT` | `0.0.0.0` / `8081` |
| `GRAPHIT_MODULES__AGENT` | `false` (no agent CLI in the image) |
| `GRAPHIT_MODULES__DREAM` | `false` |
| `GRAPHIT_ENTRYPOINT_HOOKS_DIR` | `/docker-entrypoint.d` |

Configure the Broker provider in the volume before starting, then pass the browser settings:

```bash
docker run --rm -v graphit-global:/home/graphit/.graphit ghcr.io/graphit-labs/graphit-code:latest \
  graphit --non-interactive provider add company --type broker \
  --broker-endpoint https://broker.example.com --mcp-resource https://graphit.example.com/mcp \
  --s3-credential-source broker

docker run -d --name graphit -p 127.0.0.1:8081:8081 \
  -v graphit-global:/home/graphit/.graphit \
  -e GRAPHIT_TASK__BROWSER='{"providers":["company"],"project_endpoint":"https://broker.example.com/v1/project/access/authorize","public_origin":"https://graphit.example.com"}' \
  ghcr.io/graphit-labs/graphit-code:latest
```

Other details:

- **Repositories**: mount them at stable paths and register them with `graphit init` or
  `graphit projects` inside the container.
- **Startup scripts**: executable files in `/docker-entrypoint.d` run in name order before the
  daemon starts; a failing script stops startup.
- **Health and shutdown**: `docker exec graphit graphit daemon status`;
  `docker stop --time 15 graphit` shuts down cleanly. Data stays in the volume.
- **GPU**: use a CUDA-enabled release image, `--gpus all`, and select `cuda` on the provider
  ([AI models](ai-models.md)).
- **Agents inside the container**: build a derived image that installs the agent CLI and set
  `GRAPHIT_MODULES__AGENT=true`.
- **Build locally**: `make release`, extract `.build/dist/graphit-linux-amd64.tar.gz` into
  `.build/release`, then `docker build -t graphit-code:dev .`.
