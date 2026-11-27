# Records: Task and Memory

`crates/graphit-records` stores the two record families that agents write:

- **Task** — sessions (a durable user request and its strategy) and tasks (units of work with
  status, dependencies, schedule, checks and comments).
- **Memory** — durable facts, decisions, conventions and corrections, per project or per user.

Both are Lance datasets with one table each, a `kind` discriminator column and full history kept
as rows. HTTP/MCP entry points are in `graphit-app` (`task_server/`, `task_entry/`,
`memory_entry.rs`, `source_server/record_tools.rs`, `foreground_memory/`).

## Datasets

| Store | Path | Scope |
|---|---|---|
| Task | `<global>/projects/<id>/task/index.lance` | PROJECT |
| Memory | `<global>/projects/<id>/memory/index.lance` | PROJECT |
| User memory | `<global>/users/<namespace>/runtime/memory/index.lance` | USER (namespace derived from verified issuer/subject, or the local installation identity) |

With S3 enabled the same datasets live at the remote `corpora/{task,memory}` roots (see
[Storage](storage_layout.md#remote-storage-s3)). Local writes are serialized by a sibling
`writer.lock`; every write is a `MergeInsert` on `row_key` on the version's branch.

## Task table

`task_store/rows.rs`. Row kinds (`row_key` patterns):

| Row | Content |
|---|---|
| `task/<id>`, `session/<id>` | current head; `payload` = full record |
| `task_creation/<id>`, `session_creation/<id>` | immutable creation snapshot |
| `task_event/<id>/<rev>`, `session_event/<id>/<rev>` | one lifecycle event per revision (actor, kind, time, record snapshot) |
| `task_comment/<task>/<seq>` | comments: Note, Decision, Problem, Lesson, Knowledge |
| `embedding/<source_key>` | vector for a record |
| `reference_projection` | outbound typed references |

Head rows also expose query columns: `record_id`, `session_id`, `title`, `task_type`,
`priority`, `status` (`open | in_progress | completed | cancelled`), `parent_id`,
`dependencies`, `start_date`/`end_date`/`due_date` (calendar days, used by the Gantt view via
`task_schedule.rs`), `owner`, `progress`, `flagged`, `revision`, timestamps, `checks`, and
`public_search` (derived JSON indexed for FTS). IDs are ULIDs.

`gates.rs` derives readiness (open and all dependencies complete), completion conditions and
whether a session can close. `task_spec.rs` plans revisions of a task specification.

## Memory table

`memory_store/rows.rs`. Row kinds: `head/<id>`, `creation/<id>`, `revision/<id>/<rev>`
(`{actor, operation, before, after}`), `references/<id>/<rev>`, `embedding`.

A memory record is `{id, revision, title, body, attributes, tags, references, created_by,
updated_by, created_at, updated_at}`. `memory_attributes.rs`: class `Fact | Skill | Tension |
Decision | Convention | Correction`, plus independent `mandatory` (injected at session start)
and `important` flags. Mutations: Update, Delete, Promote/Demote (project ↔ user), and automatic
fold/delete used by Dream. Embedding columns are nullable and stored on the same table.

Search for both stores: JSON full-text index + vectors, fused with RRF (k = 60).

## References

`reference_projection.rs` normalizes authored references between records and documents:
`{target_kind: task|session|memory|knowledge, scope: Project(id)|User(id), id, context?,
relation, field?}`. Readers show outbound references and inbound backlinks
(`graphit references ...`, `/api/records/references`).

## Git records

`git_records.rs` (+ `graphit-data/src/lance_branch_store/git_refs.rs`,
`graphit-app/src/git_records.rs`). Task and PROJECT Memory follow the Git history of the
checkout:

| Git event | Effect on the datasets |
|---|---|
| commit / applypatch | tag the current head as `git-<oid>` (immutable Lance tag) |
| checkout | restore the snapshot tagged for the new commit (or branch shallowly from it) |
| merge | three-way merge per record family between base, ours and theirs; conflicts are reported (`concurrent_record_edit`, `dirty_records`, ...) |
| post-rewrite (amend, rebase) / reference-transaction (committed) | delivered as old→new commit pairs and ref updates so record snapshots follow rewritten history and new branches |

Hooks are registered with `graphit git install` through Git's config-based hook registry (see
[Core](core-and-filesystem.md#git-integration)) when the Task or Memory module is enabled.
`graphit git snapshot|restore` expose the same operations manually. USER memory is not
Git-versioned.

## Dream

Dream (`graphit-daemon/src/dream*`, scheduled by `graphit-app/src/foreground_dream.rs`) is
opt-in, idle-triggered Memory consolidation:

- Enabled with `dream.enabled = true`; requires `dream.model` and `dream.program`. Defaults:
  idle 7200 s, max duration 600 s, 2 retries, 30 s backoff.
- Runs the Codex CLI non-interactively in a temporary directory with tools, shell and MCP
  servers disabled. The prompt (`templates/agent-instructions/policy/prompts/dream-consolidation.md`,
  user variant for USER memory) lists memories; the model returns only a JSON proposal:
  `fold` (merge or conflict members into a survivor) or `delete`, each with the expected revision.
- `dream/recipe.rs` validates the proposal and applies it step by step through the automatic
  Memory operations; a changed revision aborts that step.

## Agent contract

> **Being simplified.** Today the agent-facing Task/Memory contract includes claim tokens,
> leases and heartbeats on tasks and sessions, revision compare-and-swap, idempotency keys on
> creation, mandatory reasons on several transitions and mandatory test checks, exposed through
> ~30 Task tools and separate Memory tools (`task_protocol/`, `task_server/catalog.rs`). A
> planned change removes these mechanisms from the agent contract and folds the tools into a
> single permission-filtered catalogue. The storage model above is not affected.
