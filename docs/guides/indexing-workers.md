---
title: "Repository indexing workers"
description: "Run Graphit Code workers that index the repositories registered in a Graphit Broker and publish every branch to the Hub."
---

# Repository indexing workers

A [Graphit Broker](https://github.com/graphit-labs/graphit-broker) can keep Git repositories
indexed. An admin registers a repository in the Broker console; a Graphit Code **worker**
leases jobs from the Broker, fetches the repository with its own SSH key or HTTPS token,
indexes every branch whose tip has a `.graphit/project.json`, and publishes each branch to the
Hub. People then install a branch like any Hub artifact, for example `branch/main@latest`, or
the default branch as `branch/default@latest`.

The Broker only coordinates: it never runs Git and holds no Git credential. The worker does all
the Git work. The Broker guide *Repository indexing* covers registration, webhooks and the job
API.

## What a worker publishes

| Hub artifact | Version | Contents |
|---|---|---|
| `knowledge` `branch/<branch>` | `<sha12>`, the commit's first 12 hex digits | The branch's Knowledge (docs and README), with vectors when the Broker serves embeddings |
| `ast` `branch/<branch>` | `<sha12>` | The branch's code graph, with SCIP symbols when the worker has Docker (see [SCIP](#scip)) |
| both types, `branch/default` | the default branch's `<sha12>` | A copy of the default branch's snapshot, whatever that branch is called |

Each publish moves the artifact's `latest` to the new snapshot. Knowledge is published first,
then AST. Snapshots carry the tags `auto-indexed`, `branch:<name>` and `commit:<sha>`, and the
author is the Broker's bot, `graphit-indexer`.

- **`branch/default`.** After the default branch publishes (or moves `latest`), the worker
  copies the snapshot to `branch/default` inside the Hub's storage (`graphit hub alias`: the
  objects are copied server-side, the root is rewritten for the alias's ID) and points its
  `latest` there. Retention, retirement and payload collection apply to it as to the branch.
- **Retention.** After publishing, the worker keeps the newest `retain` snapshots (the Broker's
  `retain_snapshots`, 3) plus `latest` and unpublishes older ones from the catalogue
  (`graphit hub unpublish --retain N`). Payloads stay in storage for installed contexts.
- **Payload collection.** Installed contexts read payloads straight from storage, so an
  unpublished snapshot keeps its files for the Broker's `payload_grace` (30 days by default).
  Then the Broker sends a `gc` job and the worker deletes them (`graphit hub purge`), except
  for snapshots a catalogue lists again (a reset republished them).
- **Resets.** When a branch's head is a snapshot the catalogue still holds (the branch was reset
  to an older commit), the worker only moves `latest` back to it
  (`graphit hub set-latest`), without indexing again.
- **Retirement.** When a branch is deleted or loses its marker, the Broker sends a `retire` job:
  the worker unpublishes every version of both artifacts (`graphit hub unpublish
  --all-versions`).
- **The project name.** Only the default branch writes the Hub project's metadata (its name);
  other branches publish with `--skip-project-metadata`.
- The Hub page groups these artifacts under the project as **Branches**: each branch with its
  latest snapshot (`main@<sha12>`), *updating* while AST and Knowledge differ, its older
  snapshots, and **Make latest** to roll a branch back.

![A repository in the Broker console: two indexed branches with their published snapshots and the jobs that made them](../site/assets/broker-repositories.jpg)

## Which daemons run jobs

A worker is signed in like a shared server: the installation's one provider is the Broker, and
it signs in with a **service credential** (`graphit login --service-credential-file`) whose
identity holds `indexing:work`. That credential leases jobs; it cannot publish. Each job's own
installation then signs in to the same Broker with the **job token** the lease carries (the
`graphit-indexer` bot, valid until the job ends), through the same service sign-in.

A daemon runs indexing jobs only when **both**:

- `indexing.run_jobs` is `true` (the default in worker mode; off for other daemons), and
- the installation is signed in to its Broker with a service credential.

So:

- **Developer daemons** run no jobs: `run_jobs` is off, and a person's sign-in never counts.
  They never read `indexing.ssh`.
- **A shared server** (the Compose `graphit` service) is signed in with a service credential
  but runs no jobs (`indexing.run_jobs` stays off; Compose also sets
  `GRAPHIT_INDEXING__RUN_JOBS=false`). It never fetches for indexing and needs no SSH key or
  `known_hosts`.
- **A dedicated worker** runs `graphit daemon --worker`, or sets `daemon.mode: worker`. It has
  no listener, web UI, MCP, Now or inventory: it only runs jobs. Its sign-in, key and
  `known_hosts` are checked at startup, and a missing one stops it with a clear message.

A daemon with `indexing.run_jobs: true` that is not in worker mode runs jobs beside its own
projects, in installations that never appear in its UI or inventory. Prefer a dedicated worker.

## Set up a worker

1. **In the Broker console**, under **People & services**, create a service identity for the
   worker (for example `graphit-worker-1`) and issue it a token. Give it a grant with the
   capability `indexing:work` on all projects (`*`). Save the token (`gb_sc_…`) in a file
   readable only by the worker.
2. **Sign the worker in to the Broker** with that credential, the same way a shared server
   signs in (the Broker becomes the installation's one provider):

   ```bash
   graphit provider add company --type broker --broker-endpoint https://broker.example.com
   graphit login --provider company --profile company \
     --service-credential-file /etc/graphit/worker-credential
   ```

   The credential is never refreshed: it lasts until it expires or is revoked. To rotate it,
   issue a new one and run the `login` line again.

3. **A Git credential.** For SSH remotes, an SSH key the worker fetches with, without a
   passphrase (the worker never prompts). For HTTPS remotes, a token: see
   [HTTPS remotes](#https-remotes). For SSH, put
   the Git hosts' keys in a `known_hosts` file you checked against the providers' published
   fingerprints ([GitHub](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/githubs-ssh-key-fingerprints),
   [GitLab.com](https://docs.gitlab.com/user/gitlab_com/#ssh-host-keys-fingerprints),
   [Bitbucket Cloud](https://support.atlassian.com/bitbucket-cloud/docs/configure-ssh-and-two-step-verification/)):

   ```bash
   ssh-keygen -t ed25519 -N '' -C graphit-worker -f worker/id_ed25519
   ssh-keyscan github.com > worker/known_hosts   # then compare with the published fingerprints
   ```

4. **Configure and start it:**

   ```bash
   graphit config set --global indexing.ssh.key_file /etc/graphit/id_ed25519
   graphit config set --global indexing.ssh.known_hosts_file /etc/graphit/known_hosts
   graphit daemon --worker
   ```

5. **Authorize the key.** Once the worker connects, the Broker console lists it under
   **Repositories → Workers** with its key fingerprint. Add the public key on the Git host: as a
   read-only deploy key on one repository, or on a read-only machine user for many. A GitHub
   deploy key belongs to exactly one repository; GitLab can enable one deploy key on several
   projects.

**Which repositories a worker gets.** `indexing.allowed_hosts` is also the list of Git hosts the
worker tells the Broker it can reach: the Broker leases it only jobs of repositories on those
hosts. Leave it empty and the worker gets every repository, so it must be able to read all of
them.

### With Docker Compose

[`docker/server`](../../docker/server) has a `graphit-worker` service: the same image with
`GRAPHIT_DAEMON__MODE=worker`, and the service credential, key and `known_hosts` as secrets
from `docker/server/worker/`. It signs in once with the credential; the main `graphit` service
sets `GRAPHIT_INDEXING__RUN_JOBS=false` and gets no key.

```bash
cd docker/server
mkdir -p worker
ssh-keygen -t ed25519 -N '' -C graphit-worker -f worker/id_ed25519
ssh-keyscan github.com > worker/known_hosts      # check against the published fingerprints
printf %s "$WORKER_TOKEN" > worker/credential     # the gb_sc_ token from the Broker console
sudo chown -R 10001:10001 worker && sudo chmod 0600 worker/*
docker compose run --rm -T graphit-worker graphit --non-interactive provider add company \
  --type broker --broker-endpoint "https://$BROKER_HOST"
docker compose run --rm -T graphit-worker graphit --non-interactive login --provider company \
  --profile company --service-credential-file /run/secrets/graphit-worker-credential
docker compose up -d graphit-worker
```

OpenSSH refuses a key that group or others can read; the worker reports that as
`ssh_key_permissions`. The service's health check runs `graphit daemon status`, which in worker
mode reports when the worker last reached the Broker (below).

**SCIP needs Docker.** As above, the worker has no Docker and indexes with the native AST only.
To run the SCIP images, add [`compose.scip.yaml`](../../docker/server/compose.scip.yaml): it
mounts the host's Docker socket into `graphit-worker` (the image has the `docker` CLI) and its
work directory at the same path on the host and in the container, since the host's Docker mounts
each job's checkout by its host path:

```bash
sudo install -d -o 10001 -g 10001 -m 0700 /srv/graphit-worker
printf 'WORKER_DIR=/srv/graphit-worker\nDOCKER_GID=%s\n' "$(stat -c %g /var/run/docker.sock)" >> .env
docker compose -f compose.yaml -f compose.scip.yaml up -d graphit-worker
```

The Docker socket gives the worker control of the host's Docker; give it to a worker only on a
host where that is acceptable.

### Health

`graphit daemon status` reports the worker. A dedicated worker has no listener, so its status is
the worker's alone, and it exits non-zero when the worker has not reached the Broker for two
minutes:

```json
{"state":"running","mode":"worker","indexing_worker":{"worker_id":"worker-01j…","pid":12,
 "last_contact_age_seconds":7,"healthy":true,"work_dir":"/home/graphit/.graphit/indexing"}}
```

A daemon that runs jobs beside its projects adds the same `indexing_worker` object to its normal
status.

## How a worker runs Git

The worker runs the system `git`, which runs OpenSSH or HTTPS, as the daemon's user.

- **Keys.** With no `indexing.ssh.key_file`, ssh uses its default identities from `~/.ssh` and
  your `~/.ssh/config` (put per-host keys in `Host` blocks there, or in
  `indexing.ssh.config_file`). With `key_file` set, the worker adds
  `-i <key_file> -o IdentitiesOnly=yes`. An `ssh-agent` socket (`SSH_AUTH_SOCK`) is used when
  present.
- **Host keys** are checked strictly on every connection
  (`StrictHostKeyChecking=yes`, `UserKnownHostsFile=<known_hosts_file>`): there is no trust on
  first use. An unknown or changed host key fails the job at once with `host_key_unknown` or
  `host_key_changed`. OpenSSH also trusts the system-wide `/etc/ssh/ssh_known_hosts`.
- **No prompts:** `BatchMode=yes`, so a key with a passphrase fails with `git_auth_failed`.
  Options given on the command line win over any ssh config.
- **Environment:** every call starts from an empty environment with `HOME`, `PATH`,
  `LC_ALL=C`, `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS=/bin/false`, `SSH_ASKPASS=/bin/false`,
  `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_LFS_SKIP_SMUDGE=1` and
  `GIT_SSH_COMMAND`.
- **Only SSH and HTTPS:** `-c protocol.allow=never -c protocol.ssh.allow=always
  -c protocol.https.allow=always` blocks `file://`, `ext::`, plain HTTP and local paths;
  hooks (`core.hooksPath=/dev/null`), fsmonitor, credential helpers (`credential.helper=`) and
  HTTP redirects (`http.followRedirects=false`) are off, and git never recurses into
  submodules itself. The repository URL from the Broker is checked again: SSH, scp or HTTPS
  form (no credentials, query or fragment in it), no leading `-`, and the host in
  `indexing.allowed_hosts` when that list is set.

### HTTPS remotes

A repository registered as `https://host/org/repo.git` is fetched over HTTPS with the worker's
own token:

```bash
printf %s "$TOKEN" > /etc/graphit/git-token && chmod 0600 /etc/graphit/git-token
graphit config set --global indexing.https.token_file /etc/graphit/git-token
graphit config set --global indexing.https.hosts '["github.com"]'
graphit config set --global indexing.https.username x-access-token   # the default
```

- The token goes as HTTP Basic credentials (`<username>:<token>`), through configuration in
  git's environment (`GIT_CONFIG_*`, `http.https://<host>/.extraHeader`), never on a command
  line or in a URL, and only to the hosts in `indexing.https.hosts` (`host` or `host:port`;
  `indexing.allowed_hosts` when unset). Redirects are not followed, so it never reaches
  another host.
- Use a read-only token: a GitHub fine-grained token with *Contents: read* (user name
  `x-access-token`), a GitLab deploy or project token with `read_repository` (any user name),
  a Bitbucket Cloud repository access token (`x-token-auth`), or a Gitea/Forgejo token with
  repository read.
- `indexing.https.ca_file` adds CA certificates for a self-hosted server.
- Errors: `git_auth_failed` (401, 403 or no token for the host) and `tls_failed` (the server's
  certificate is not trusted).

### Submodules

With **Submodules** on for the repository (Broker console), an index job checks out the
submodules its commit pins, recursively (3 levels, 64 submodules at most):

- only on the **same transport and host** as the repository (relative URLs such as
  `../lib.git` resolve against it), with the same credentials; others are skipped and listed
  in the job log;
- at the commit the superproject pins (a gitlink), from a clone of their own in the cache
  (`cache/<repo>s<url hash>.git`);
- at a path inside the checkout, without `..`, `.git` or links on the way.

`.gitmodules` is read from the commit with `git config --blob … --no-includes`; git never runs
`submodule update`.

### Partial clones

With **Partial clone** on, the repository's cache is a blob-less partial clone
(`--filter=blob:none`): fetches bring commits and trees only, and git fetches the blobs it
reads (markers, then the files of a checkout) from the remote on demand, with the same
credentials. Use it for very large repositories; each scan then fetches one marker per branch.
The Git host must allow filters (GitHub, GitLab and Gitea do; a self-hosted `git-http-backend`
or `git-upload-pack` needs `uploadpack.allowFilter`).

## Cache and jobs

```text
indexing.work_dir/            (default <installation>/indexing)
  cache/<repo>.git/           bare clone per repository (full, or blob-less), shared by jobs
  cache/<repo>s<hash>.git/    a submodule's clone
  cache/<repo>.lock           one fetch or checkout at a time per repository
  jobs/<job>/src/             the job's commit, on its branch (removed after the job)
  jobs/<job>/state/           the job's own installation (removed after the job)
  worker.json                 the worker ID, stable across restarts
  health                      the last lease poll or heartbeat that reached the Broker
```

- A **probe** reads the default branch (`git ls-remote --symref`) and its marker.
- A **scan** fetches every branch (`+refs/heads/*:refs/heads/*`, with `--prune`) and reports
  each head and marker (`git cat-file blob <sha>:.graphit/project.json`).
- An **index** job fetches its branch; if the branch moved it reports `superseded`. It checks the
  marker (the pinned project, not `ephemeral`), checks the commit out with its branch (a clone
  that shares the cache's objects, so the branch is the project version) and indexes it with the
  daemon's own pipeline: a `graphit daemon foreground` on that checkout, in a separate
  installation under `jobs/<job>/state`. That installation has the Broker as its one provider,
  signed in with the job's token through the service sign-in (checked by the Broker's
  `GET /v1/identity` as the bot), and `broker.presence: false`
  (it never appears in the Broker's inventory or Now), so Knowledge and AST embeddings go
  through the Broker's `/v1/embeddings` when its discovery document advertises embeddings;
  without them the job indexes without vectors and reports `"embeddings":"none"`. The job
  daemon's `PATH` holds `git`, `graphit` and, when the worker's Docker answers, `docker`, so
  it runs SCIP like a client ([SCIP](#scip)); task, memory, agent, hooks and Dream modules are
  off. When indexing is done the worker checks the branch head again, then publishes Knowledge
  and AST with the job token, copies the default branch's snapshot to `branch/default`, and
  applies retention.
- **The repository's project settings.** A job honours the checkout's `.graphit/project.json`
  like the client does, AST, Knowledge and SCIP settings (`ast.scip.*`) included. It drops only
  what a throwaway job checkout has no use for: `githooks` (a job never commits, so hooks are
  never installed), and the job installation's own plumbing, which the project must not change:
  `modules.*` other than `ast`, `knowledge` and `embedding` (the job runs no Task, Memory,
  agents, hooks, sync or Dream and always publishes), `agent`, `agents.*`, `ai.*`, `mcp.*`
  (the job's loopback listener), `broker.*` (its Broker sign-in and presence), and `daemon.*`
  and `indexing.*` (a job daemon starts no local model servers and is never a worker).
- **`retire` and `prune` jobs** start a job daemon on an empty directory with the job token and
  edit the two catalogues through it (and `branch/default`'s for the default branch); nothing
  is fetched.
- **`gc` jobs** do the same to delete the payloads of the snapshots the Broker lists: every
  object under each version's prefix, unless the version's catalogue lists it again. A `gc`
  job only touches its branch's artifacts and `branch/default`.
- Fetches are limited by `indexing.cache.fetch_timeout` and `indexing.cache.max_fetch_bytes`
  (the clone's growth): a watchdog measures the clone every two seconds while git runs and stops
  a fetch that grows it past the limit, and the size is checked again when git ends. After a scan the least recently used clones that no job holds are
  removed until the cache fits `indexing.cache.max_bytes` and `max_repositories`. A broken clone
  is deleted and cloned again once.
- The worker renews its lease every quarter of the Broker's lease time. If the Broker answers
  that the lease is lost or the job was cancelled, the worker stops the job.
- On shutdown the worker stops leasing and lets running jobs finish; a job that cannot finish
  loses its lease, and the Broker requeues it.

## SCIP

A worker indexes exactly like the Graphit client on a developer's machine, with the same code:
when Docker is available, the SCIP images first, and Graphit's native AST (Tree-sitter or
ANTLR) when Docker or an image is unavailable or an indexer fails. The job still succeeds
without SCIP.

- **Docker.** Before each index job the worker asks its `docker` for the server version. When
  it answers, `docker` joins the job daemon's `PATH`, with the worker's `DOCKER_HOST` and
  `DOCKER_CONFIG` (or its `~/.docker`). Otherwise the job log says `no Docker: native AST only`.
- **Images.** Graphit's images (`ghcr.io/graphit-labs/graphit-scip-<family>:<ast.scip.version>`)
  are trusted by Graphit; images the repository configures in its project settings
  (`ast.scip.parsers`, `ast.scip.version`, …) are trusted by that repository's owners, as on
  their machines. A repository turns SCIP off with `ast.scip.enabled: false`.
- **Isolation** is Docker's, as on a client: the container sees the checkout read-only (its
  build output goes to an overlay, never the checkout), a cache and an output directory, not the
  worker's keys, tokens or other jobs. No other sandbox layer is added.
- **Operator settings** reach jobs through the worker's environment, as they reach a client
  daemon: `GRAPHIT_AST_SCIP_PULL_POLICY` (`always`, the default, `missing` or `never`) and
  `GRAPHIT_AST__SCIP__IMAGE_REPOSITORY` / `GRAPHIT_AST__SCIP__VERSION` for a mirror of the images.

The job log in the console lists each SCIP run (`AST SCIP …` lines): the image, the index size,
or why the job fell back to the native AST.

## Checking it end to end

`scripts/check-indexing-containers.sh` runs the whole flow on one machine: an OpenSSH Git
server, an HTTPS Git server (`git-http-backend` behind Apache with a scratch CA) and MinIO in
containers built from the pinned `debian:trixie-slim` base, a Broker and a worker as local
processes, and a fake GitLab API. It registers a repository (the Broker creates its webhook
through the API), indexes two branches, sends GitLab-signed pushes, checks retention, a reset
that only moves `latest`, `branch/default`, secret rotation with its grace window, a deleted
branch's retirement, payload collection after the grace, worker health and host routing, an
HTTPS repository with a submodule and a partial clone, and a deletion that retires every branch.
The worker first runs with a `docker` that reaches no daemon and indexes with the native AST.
With `SCIP_IMAGES` and `SCIP_VERSION` (a Graphit SCIP Go image `<SCIP_IMAGES>-go:<SCIP_VERSION>`,
for example built from graphit-scip) it then restarts with Docker and indexes a Go repository
with SCIP. It removes everything it created (`gt-idx-*` only):

```bash
BROKER_BIN=…/graphit-broker GRAPHIT_BIN=target/debug/graphit \
  EMBEDDINGS_BUNDLE=…/gemma scripts/check-indexing-containers.sh
```

## Settings

See the `indexing.*` keys in [Configuration keys](../reference/configuration-keys.md#indexing).

## Troubleshooting

| Job error | Meaning |
|---|---|
| `host_key_unknown`, `host_key_changed` | The Git host's key is missing from, or differs from, `known_hosts` |
| `git_auth_failed` | The host refused the worker's key or token: authorize its fingerprint, check the token and `indexing.https.hosts`, or the key has a passphrase |
| `tls_failed` | The HTTPS server's certificate is not trusted: add its CA with `indexing.https.ca_file` |
| `ssh_key_permissions` | The key file is readable by group or others |
| `repository_not_found` | Wrong URL, or the key cannot see the repository |
| `fetch_too_large` | The fetch grew the clone by more than `indexing.cache.max_fetch_bytes` |
| `index_failed`, `index_timeout`, `job_daemon_failed` | Indexing failed; the job's log tail in the console has the job daemon's last lines |
| `publish_failed` | The Hub publication (or moving `latest`) was refused, for example by the bot's grant |
| `unpublish_failed` | A `retire` or `prune` job could not edit the catalogue; after an index job, retention failures only queue a `prune` job |
| `marker_invalid` | The checkout's `.graphit/project.json` could not be read to filter its settings |
| `submodule_failed` | A same-host submodule could not be fetched or checked out |
| `purge_failed` | A `gc` job could not delete unpublished payloads |
