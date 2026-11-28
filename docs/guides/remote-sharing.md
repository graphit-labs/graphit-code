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

A **provider** says where you connect (local, S3, Broker); an **account profile** is your login on
it. A fresh installation has a `local` provider and needs no login.

```bash
graphit provider list | show <name>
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
`--s3-credential-source aws-chain --allow-aws-credential-chain`, or `graphit login … --aws-profile
<name>`. Task and project Memory then read and write the bucket directly; code and docs indexes
stay local (share them through the [Hub](hub.md)). S3 errors are reported, never replaced by local
storage.

## Option 2: Graphit Broker

```bash
graphit provider add company --type broker --broker-endpoint https://broker.example.com
graphit login --provider company --profile work            # opens the browser
graphit login --provider company --profile work --device   # code-based login without a browser
```

You sign in once with the Broker (which may use Entra ID, Okta, Keycloak, Auth0, … behind it). The
Broker decides which projects and Hub catalogs you can read or write, hands out short-lived S3
credentials per project when it offers storage, and can serve embedding and rerank
(`--embedding-mode broker --rerank-mode broker`). Identity providers, roles and storage are
configured on the Broker.

## Web UI with Broker sign-in

With a Broker account active, `graphit ui` signs you in through the Broker. For a server others
reach, set the public HTTPS address:

```bash
graphit config --global set task.browser \
  '{"providers":["company"],"project_endpoint":"https://broker.example.com/v1/project/access/authorize","public_origin":"https://graphit.example.com"}'
graphit daemon restart
```

Browser sessions live in daemon memory; sign in again after a restart. Fields are in the
[key reference](../reference/configuration-keys.md#browser).

## HTTP MCP for remote agents

The daemon serves MCP at `/mcp`. Register the public MCP URL on the Broker provider:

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

The container runs the daemon in the foreground with MCP and the web UI on port 8081, as UID/GID
10001 (volumes must be writable by that user).

| Variable | Default in the image |
|---|---|
| `GRAPHIT_GLOBAL_DIR` | `/home/graphit/.graphit` |
| `GRAPHIT_AGENT` | `codex` |
| `GRAPHIT_MCP__HOST` / `GRAPHIT_MCP__PORT` | `0.0.0.0` / `8081` |
| `GRAPHIT_MODULES__AGENT` | `false` (no agent CLI in the image) |
| `GRAPHIT_MODULES__DREAM` | `false` |

Configure the Broker provider in the volume first, then pass the browser settings:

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

- **Repositories**: mount them at stable paths and run `graphit init` inside the container.
- **Startup scripts**: executables in `/docker-entrypoint.d` run in name order before the daemon;
  a failing script stops startup.
- **Health and shutdown**: `docker exec graphit graphit daemon status`;
  `docker stop --time 15 graphit`. Data stays in the volume.
- **GPU**: a CUDA-enabled release image, `--gpus all`, and `cuda` on the provider
  ([AI models](ai-models.md)).
- **Agents inside the container**: a derived image with the agent CLI and
  `GRAPHIT_MODULES__AGENT=true`.
- **Build locally**: `make release`, extract `.build/dist/graphit-linux-amd64.tar.gz` into
  `.build/release`, then `docker build -t graphit-code:dev .`.
