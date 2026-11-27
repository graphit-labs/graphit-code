# Core and filesystem

`graphit-core` holds the shared contracts that every other crate uses. It has no native library
dependencies. `graphit-fs` contains the small amount of platform-specific filesystem code.

## Brand

`brand.rs` defines `Brand`, a validated key (default `graphit`; release builds take it from
`GRAPHIT_BUILD_BRAND` via `graphit-app/build.rs`). Everything user-visible is derived from it:

| Derived name | Rule | Default |
|---|---|---|
| Project/global directory | `.<key>` | `.graphit` |
| Environment prefix | uppercase, `-` → `_` | `GRAPHIT` |
| Binary | `<key>` | `graphit` |
| MCP server / skill / tool names | `<key>-<module>-mcp`, `<key>-<module>`, `<key>_<parts>` | `graphit_task_search` |

Keys `git`, `gitignore`, `gitattributes`, `gitmodules` and keys longer than 64 bytes are
rejected. A private distribution changes the brand at build time; no runtime code hard-codes
`graphit`.

## Paths

`project_paths.rs`:

- `InstallationPaths::resolve(brand, start, home, override)` — the global root is `--global-dir`,
  else `<PREFIX>_GLOBAL_DIR`, else `<home>/.graphit`. Relative overrides resolve against the
  process start directory. The global root can never itself be a project.
- `ProjectPaths` — a checkout with a `.graphit/` directory. `project_runtime(id, parts)` resolves
  `<global>/projects/<project-id>/<parts>`, validating every component as a portable file name.

`project_root.rs` discovers the project root by walking up from the start directory to the
first directory containing `.graphit/project.json` or `.git`. A corrupt identity file is an
error, never a reason to fall back to an outer project.

The complete on-disk layout is in [Storage layout](storage_layout.md).

## Project identity

`project_identity.rs`. The identity lives in `.graphit/project.json` together with project
settings:

```jsonc
{
  "id": "01J...",            // ULID, generated once by `graphit init`
  "name": "my-service",      // [a-z0-9._-], 1-64 chars
  "description": "...",
  "cluster": {"team": ["payments"]},
  "ephemeral": false,
  "settings": {"knowledge.docs_dir": "docs"},
  "githooks": {"pre-commit": ["cargo xtask check"]}
}
```

- The ULID is the storage key: moving or cloning a checkout keeps its data; two checkouts of
  the same project share it. An existing ID is never replaced.
- `ephemeral` projects get no persistent stores.
- Identity and config writers share `.graphit/.project.json.lock` and rewrite the file
  atomically, each preserving the other's sections. Limits: 64 KiB identity, 256 KiB file.
- `cluster` is free-form label metadata used for grouping projects (Ecosystem view, project
  listing filters); there is no automatic sibling discovery.

## Configuration

`config/`. Values are looked up through five layers; the first that has the key wins:

```
Command (-c key=value) > Environment > Project (.graphit/project.json "settings")
  > Global (<global>/config.json "settings") > Distribution defaults
```

- Keys are dotted, lowercase (`knowledge.docs_dir`). Environment form: dots become `__`,
  prefixed and uppercased: `GRAPHIT_KNOWLEDGE__DOCS_DIR`.
- Some keys are restricted: secrets (`client.secret`, `ui.auth.cookie_encryption_key`) and
  installation-bound keys (`unit.id`, `ai.cli`, `models.*.id`) cannot be stored in a project;
  credentials (`hub.*`, `mcp.api_key`, `ai.embedding.*`, `ai.rerank.*`) live in `auth.json`,
  not config; `modules.daemon_ui` can only come from the environment.
- Module switches `modules.<name>` exist for `task`, `memory`, `ast`, `knowledge`, `hub`,
  `daemon`, `sync`, `embedding`, `hooks`, `agent`, `dream`, `daemon_ui`. All default on except
  `dream` and `daemon_ui`.
- `ConfigStore::{global, project}` writes under a file lock with atomic replace.

The full key catalogue is generated in [configuration keys](../reference/configuration-keys.md).

## Project inventory and versions

`project_inventory.rs` maintains `<global>/project-inventory.json` (lock
`.project-inventory.lock`): every known project with its retained versions and checkouts
(`path`, `selected_version`, `default_version`, checkout kind `NonGit | Branch | Detached`). The
daemon uses it to decide which checkouts to supervise; it is not an access-control list.

`git_checkout.rs` / `version_context.rs` choose the **project version** for a checkout:

| Checkout state | Version |
|---|---|
| Not a Git repository | `main` |
| On a branch | branch name |
| Detached HEAD | `git:<commit>` |

The default version is the default branch (`origin/HEAD`, then `main`, `master`, first local
branch). `--project-version` / `GRAPHIT_PROJECT_VERSION` override the selection. Each version
maps to a Lance branch name via `project_version::lance_branch_name`: the default version uses
the default branch; safe names (`[A-Za-z0-9._/-]`, not `main`, no `..`, no `.lock`) are used
as-is; anything else becomes `h-<hex>`.

Git is invoked with a sanitized environment (`GIT_*` removed, `GIT_CONFIG_NOSYSTEM=1`,
`GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`) and bounded output (`process.rs`, 64 KiB).

## Files and locks

- `file_lock.rs` — `FileLock` over `File::try_lock`, polled (≤ 50 ms) with deadline and
  cancellation. Lock files are never deleted.
- `local_files.rs::atomic_replace` — writes `.write-*` in the same directory, fsyncs the file,
  renames over the target (following a symlinked target so the link survives).
- `private_document.rs` — bounded read + compare-and-swap write of private JSON documents
  (`auth.json`, `config.json`).
- `file_io::SnapshotContext` — the request's deadline, cancellation and identity, passed down
  through IO so long operations stop when the caller goes away.

`graphit-fs`:

- `rename_exclusive` — move without ever overwriting (rustix `renameat_with` + `RENAME_NOREPLACE`
  on Linux/macOS, `MoveFileExW` without the replace flag on Windows); never falls back to copy.
- Private files/directories — created with Unix modes 0700/0600; Windows relies on the
  user-profile ACL. Only secrets (auth, runtime key, tokens) use them.
- `graphit_core::local_files::write_atomic(path, bytes, WriteMode)` — temp file + rename; `Secret` mode is private and fsynced.
- `create_link` — symlink; on Windows falls back to a directory junction when symlink
  privilege is missing.

## Artifact store

`artifact_store/` records files that Graphit wrote into a project or the installation, so
updates and removals can detect user edits. File: `<owner root>/artifact-store.json` (+ `.lock`),
where the owner root is `<global>/projects/<id>` for a project, or `<global>/runtime[/...]` for
installation-wide artifacts.

```text
{ owner: Project{project_id} | Installation{installation_id} | User{installation_id, identity},
  entries: [ { key{adapter, artifact_type, id}, slot, source, generated_origin{package, version}?,
               destination, kind: File|Directory, mode: Link|Copy, content_hash: sha256 } ] }
```

On update or removal the current file hash is compared with `content_hash`; a mismatch is a
conflict and the user's file is left in place. Rendering happens in transient staging only.

## Git integration

- `git_hooks.rs` registers hooks through Git's config-based hook registry (Git ≥ 2.54):
  `hook.<brand>--<event>.{event,command,enabled}` in the repository's local config, serialized
  by `<git-common-dir>/.hooks-manager.lock`. No files are written into `.git/hooks`.
- `git_record_event.rs` describes `commit`, `checkout`, `merge`, `rewrite` and
  `reference_transaction` events and reads the facts (HEAD, parents, branch) from Git.
- Project `githooks` entries in `project.json` are commands run by `graphit git hook` for the
  matching event (see [Development](../development/README.md#git-hooks)).

## Other core modules

| Module | Purpose |
|---|---|
| `runtime_key.rs` | Daemon runtime secret `<global>/daemon/mcp.key` (64 hex chars), written once at start and kept in memory |
| `installation_identity.rs` | `unit.id` and `client.secret` of this installation |
| `ignore_rules.rs` | gitignore-style matcher used by `.astignore` / `.wikiignore` |
| `tcp_listener.rs` | Port reservation for the daemon listener |
| `startup_priority.rs` | Lower CPU/IO priority for background work (nice + idle IO class, `BELOW_NORMAL`) |
| `structured_output.rs` | JSON / TOON encoding of tool results |
| `pagination.rs`, `text_slice.rs`, `terminal.rs` | Cursors, UTF-8 slicing, terminal output |
