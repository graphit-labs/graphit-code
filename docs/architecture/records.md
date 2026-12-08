# Records: Task and Memory

`crates/graphit-records` stores the two record families agents write:

- **Task** — sessions (one user request and its strategy) and tasks (units of work with status,
  dependencies, schedule, acceptance criteria, progress and comments).
- **Memory** — facts, decisions, conventions and corrections, per project or per user.

The HTTP and MCP entry points live in `graphit-app` (`task_server/`, `foreground_memory/`,
`foreground_user_memory.rs`, `source_server/agent_calls.rs`).

## Datasets

| Store | Path | Scope |
|---|---|---|
| Task | `<global>/projects/<id>/task/index.lance` | project |
| Memory | `<global>/projects/<id>/memory/index.lance` | project |
| User memory | `<global>/users/<namespace>/runtime/memory/index.lance` | user (verified identity, or the local installation) |

Each is one Lance table with a `kind` discriminator, one branch per project version, and history
kept as rows. With S3 the same datasets live under the remote `corpora/{task,memory}` roots (see
[Storage layout](storage_layout.md#remote-storage-s3)). Local writes are serialized by a
`writer.lock`; each write is a merge on `row_key`.

## Task

Rows (`task_store/rows.rs`): the current head of each task and session, a creation snapshot,
one event per create, edit, status change or comment, comments, and embeddings. Head rows expose
query columns (`session_id`, `title`, `status`, `priority`, `parent_id`, `dependencies`, dates,
`owner`, `progress`, `flagged`, `revision`, timestamps) and a derived `public_search` column for
full-text search. IDs are ULIDs.

How writes behave:

- `save` creates a task or session (`kind`, no `id`) or patches the given fields. Status is
  `open | in_progress | completed | cancelled`; `in_progress` records the actor as owner. Nothing is
  exclusive: the last write wins.
- `note` with kind `progress` overwrites the record's progress and next step in place (no event
  row); other kinds append a comment.
- `gates.rs` derives only readiness: a task is ready when all its dependencies are completed.
- `get` returns a lean view; with `history` it adds the last 50 events
  `{at, actor, kind, fields_changed}`; a session includes its task heads.

The wire protocol (`task_protocol/`) has three reads (`Find`, `Get`, `SessionHeads`) and two
writes (`Save`, `Note`), served at `/api/tasks/native/{find|get|session_heads|save|note}`. Writes return `{id, status}` (save) or
`{id}` (note).

## Memory

Rows (`memory_store/rows.rs`): `head/<id>`, `creation/<id>`, `revision/<id>/<rev>`,
`references/<id>/<rev>`, embeddings. A record is `{id, revision, title, body, classification,
mandatory, important, tags, references, created_by, updated_by, created_at, updated_at}`;
classification is `fact | skill | tension | decision | convention | correction`.

Create, update and delete return `{id, revision}`; update patches only the given fields and bumps
the revision; deletion keeps the history. HTTP: `/api/memory/*` (project) and `/api/user-memory/*`
(user). Search over both stores is JSON full-text plus vectors, fused with RRF (k = 60).

## References

`reference_projection.rs` normalizes references between records and documents:
`{target: {type: task|session|memory|knowledge, id, scope?, scope_id?, context?}, relation,
field?}`. `graphit references` and `graphit_references` show outgoing references and incoming
backlinks.

## Git snapshots

Task, project Memory and shared (project) Answers follow the Git history of the checkout
(`git_records.rs`, `graphit-data/src/lance_branch_store/git_refs.rs`,
`graphit-app/src/git_records.rs`):

| Git event | Effect |
|---|---|
| commit, applypatch | tag the current head as `git-<oid>` |
| checkout | restore the snapshot of the new commit |
| merge | three-way merge per record between base, ours and theirs; conflicting edits are reported |
| rewrite, reference-transaction | follow amended, rebased and new branches |

Hooks are registered with `graphit git install` when Task or Memory is enabled; `graphit git
snapshot|restore` run the same steps by hand. User memory and private Answers are not versioned.
Answers take part only when the Answer module is enabled; a commit snapshotted before that has no
Answer snapshot, so checking it out leaves the working Answers as they are, while uncommitted
Answer edits block a destructive checkout like Memory edits. Whether a commit has a snapshot is
decided by Task and Memory alone.

## Dream

Dream (`graphit-daemon/src/dream*`, scheduled by `graphit-app/src/foreground_dream.rs`) is
opt-in, idle-time Memory consolidation. It runs `dream.program` (currently Codex) in a temporary directory
with tools disabled, gives it the memories (prompt in
`templates/agent-instructions/policy/prompts/`) and applies its JSON proposal: fold related
memories into one, or delete. Dream keeps its own revision checks so a memory edited meanwhile is
left alone.
