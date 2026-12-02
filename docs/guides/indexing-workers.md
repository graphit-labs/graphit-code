---
title: "Repository indexing workers"
description: "Run Graphit Code workers that index the repositories registered in a Graphit Broker and publish every branch to the Hub."
---

# Repository indexing workers

A [Graphit Broker](https://github.com/graphit-labs/graphit-broker) can keep Git repositories
indexed. An admin registers a repository in the Broker console; a Graphit Code **worker**
leases jobs from the Broker, fetches the repository with its own SSH key, indexes every branch
whose tip has a `.graphit/project.json`, and publishes each branch to the Hub. People then install
a branch like any Hub artifact, for example `branch/main@latest`.

The Broker only coordinates: it never runs Git and holds no SSH key. The worker does all the Git
work. The Broker guide *Repository indexing* covers registration, webhooks and the job API.

## What a worker publishes

| Hub artifact | Version | Contents |
|---|---|---|
| `knowledge` `branch/<branch>` | `<sha12>`, the commit's first 12 hex digits | The branch's Knowledge (docs and README), with vectors when the Broker serves embeddings |
| `ast` `branch/<branch>` | `<sha12>` | The branch's code graph |

Each publish moves the artifact's `latest` to the new snapshot. Knowledge is published first,
then AST. Snapshots carry the tags `auto-indexed`, `branch:<name>` and `commit:<sha>`, and the
author is the Broker's bot, `graphit-indexer`.

- **Retention.** After publishing, the worker keeps the newest `retain` snapshots (the Broker's
  `retain_snapshots`, 3) plus `latest` and unpublishes older ones from the catalogue
  (`graphit hub unpublish --retain N`). Payloads stay in storage for installed contexts.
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

## Which daemons run jobs

A daemon runs indexing jobs only when **both**:

- `indexing.run_jobs` is `true` (the default), and
- `indexing.worker_credential_file` names a readable worker credential.

So:

- **Developer daemons** have no worker credential: they never lease a job and never read
  `indexing.ssh`.
- **A shared server** (the Compose `graphit` service) sets `indexing.run_jobs: false`. It never
  fetches for indexing and needs no SSH key or `known_hosts`.
- **A dedicated worker** runs `graphit daemon --worker`, or sets `daemon.mode: worker`. It has
  no listener, web UI, MCP, Now or inventory: it only runs jobs. Its key and `known_hosts` are
  checked at startup, and a missing or unreadable file stops it with a clear message.

A daemon that has a credential and is not in worker mode runs jobs beside its own projects, in
installations that never appear in its UI or inventory. Prefer a dedicated worker.

## Set up a worker

1. **In the Broker console**, under **People & services**, create a service identity for the
   worker (for example `graphit-worker-1`) and issue it a token. Give it a grant with the
   capability `indexing:work` on all projects (`*`). Save the token in a file readable only by
   the worker.
2. **The Broker provider.** The worker reads the Broker's address from a provider in its
   `auth.json`; it needs no login:

   ```bash
   graphit provider add company --type local --broker-endpoint https://broker.example.com
   ```

3. **An SSH key** the worker fetches with, without a passphrase (the worker never prompts). Put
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
   graphit config set --global indexing.broker_provider company
   graphit config set --global indexing.worker_credential_file /etc/graphit/worker-credential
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
`GRAPHIT_DAEMON__MODE=worker`, and the credential, key and `known_hosts` as secrets from
`docker/server/worker/`. The main `graphit` service sets `GRAPHIT_INDEXING__RUN_JOBS=false` and
gets no key.

```bash
cd docker/server
mkdir -p worker
ssh-keygen -t ed25519 -N '' -C graphit-worker -f worker/id_ed25519
ssh-keyscan github.com > worker/known_hosts      # check against the published fingerprints
printf %s "$WORKER_TOKEN" > worker/credential     # the gb_sc_ token from the Broker console
sudo chown -R 10001:10001 worker && sudo chmod 0600 worker/*
docker compose run --rm -T graphit-worker graphit --non-interactive provider add company \
  --type local --broker-endpoint "https://$BROKER_HOST"
docker compose up -d graphit-worker
```

OpenSSH refuses a key that group or others can read; the worker reports that as
`ssh_key_permissions`. The service's health check runs `graphit daemon status`, which in worker
mode reports when the worker last reached the Broker (below).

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

The worker runs the system `git`, which runs OpenSSH, as the daemon's user.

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
- **Only SSH:** `-c protocol.allow=never -c protocol.ssh.allow=always` blocks `file://`, `ext::`
  and local paths; hooks (`core.hooksPath=/dev/null`), fsmonitor and submodules are off. The
  repository URL from the Broker is checked again: SSH or scp form, no leading `-`, and the host
  in `indexing.allowed_hosts` when that list is set.

## Cache and jobs

```text
indexing.work_dir/            (default <installation>/indexing)
  cache/<repo>.git/           bare, full clone per repository, shared by this worker's jobs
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
  installation under `jobs/<job>/state`. That installation is connected to the Broker like any
  Broker-connected daemon, with the job's token as its Broker key and `broker.presence: false`
  (it never appears in the Broker's inventory or Now), so Knowledge and AST embeddings go
  through the Broker's `/v1/embeddings` when its discovery document advertises embeddings;
  without them the job indexes without vectors and reports `"embeddings":"none"`. The job
  daemon's `PATH` holds only `git` and `graphit`, SCIP is off by configuration
  (`ast.scip.enabled: false`, whatever is on `PATH`), and task, memory, agent, hooks and Dream
  modules are off. When indexing is done the worker checks the branch head again, then publishes
  Knowledge and AST with the job token, and applies retention.
- **The repository's project settings.** A job honours only these settings from the checkout's
  `.graphit/project.json`: `knowledge.docs_dir`, `knowledge.include_readme`,
  `knowledge.extensions`, `ast.grammar`, `ast.grammars_whitelist`, `ast.grammars_blacklist`,
  `ast.queries_dir`, `ast.index_docs` and `ast.index_source`. Everything else is dropped before the
  job daemon starts, including `ast.scip.*` (so no Docker image a repository names ever runs),
  modules, models and `githooks`.
- **`retire` and `prune` jobs** start a job daemon on an empty directory with the job token and
  edit the two catalogues through it; nothing is fetched.
- Fetches are limited by `indexing.cache.fetch_timeout` and `indexing.cache.max_fetch_bytes`
  (the clone's growth): a watchdog measures the clone every two seconds while git runs and stops
  a fetch that grows it past the limit, and the size is checked again when git ends. After a scan the least recently used clones that no job holds are
  removed until the cache fits `indexing.cache.max_bytes` and `max_repositories`. A broken clone
  is deleted and cloned again once.
- The worker renews its lease every quarter of the Broker's lease time. If the Broker answers
  that the lease is lost or the job was cancelled, the worker stops the job.
- On shutdown the worker stops leasing and lets running jobs finish; a job that cannot finish
  loses its lease, and the Broker requeues it.

## Checking it end to end

`scripts/check-indexing-containers.sh` runs the whole flow on one machine: an OpenSSH Git server
and MinIO in containers built from the pinned `debian:trixie-slim` base, a Broker and a worker as
local processes, and a fake GitLab API. It registers a repository (the Broker creates its webhook
through the API), indexes two branches, sends GitLab-signed pushes, checks retention, a reset
that only moves `latest`, secret rotation with its grace window, a deleted branch's retirement,
worker health and host routing, then removes everything it created (`gt-idx-*` only):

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
| `git_auth_failed` | The host refused the worker's key: authorize its fingerprint, or the key has a passphrase |
| `ssh_key_permissions` | The key file is readable by group or others |
| `repository_not_found` | Wrong URL, or the key cannot see the repository |
| `fetch_too_large` | The fetch grew the clone by more than `indexing.cache.max_fetch_bytes` |
| `index_failed`, `index_timeout`, `job_daemon_failed` | Indexing failed; the job's log tail in the console has the job daemon's last lines |
| `publish_failed` | The Hub publication (or moving `latest`) was refused, for example by the bot's grant |
| `unpublish_failed` | A `retire` or `prune` job could not edit the catalogue; after an index job, retention failures only queue a `prune` job |
| `marker_invalid` | The checkout's `.graphit/project.json` could not be read to filter its settings |
