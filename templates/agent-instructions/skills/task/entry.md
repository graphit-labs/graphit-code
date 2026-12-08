# {{ brand_display }} Task

Task keeps the durable record of a demand: the session (what was asked, and the strategy), its tasks (the plan, with acceptance criteria and dependencies), progress and comments, and the commit that delivered each task. Write every description and note for a reader who never saw this conversation, so any agent can resume from the records alone.

{% include "shared/persistence-boundary.md" %}

## Workflow

Find or open the session for this demand ([references/session.md](references/session.md)), plan it as dependency-ordered tasks ([references/planning.md](references/planning.md); filled examples in [references/worked-feature.md](references/worked-feature.md) and [references/worked-system.md](references/worked-system.md)), work through ready tasks while noting progress ([references/execution.md](references/execution.md)), then close the tasks and the session. The coordinator plans and closes work; a delegate reads the IDs it was given and adds notes.

## Tools

| Need | Tool |
| --- | --- |
| Recall past work across every module (tasks, sessions, memory, Answers, docs, code) | `{{ mcp_tool_search }}` |
| List or search tasks or sessions | `{{ mcp_tool_task_find }}` |
| Read one task or session (a session includes its tasks) | `{{ mcp_tool_task_get }}` |
| Create or update a task or session, change its status | `{{ mcp_tool_task_save }}` |
| Record progress or add a comment | `{{ mcp_tool_task_note }}` |
| Follow links between records | `{{ mcp_tool_references }}` |

Saves return `{id, status}` and keep absent fields; the last write wins. `{{ mcp_tool_task_get }}` with `history: true` adds the last 50 events, and `comments: true` the comments.

## Examples

- Create a session: `{"kind": "session", "title": "Archive projects", "description": "Users can archive and restore projects", "strategy": "Flag in the store, then API, then UI"}`
- Create a task in it: `{"kind": "task", "session_id": "<session id>", "title": "Store the archived flag", "description": "Add the flag and hide archived projects from the list", "acceptance": ["Archived projects are not listed"]}`
- Start or finish it: `{"id": "<task id>", "status": "in_progress"}`, then `{"id": "<task id>", "status": "completed", "commit": "<full commit id>"}`
- Note progress (replaces the current progress): `{"id": "<task id>", "body": "Flag stored and listed queries filter it", "next_step": "Add the restore endpoint"}`
- Comment a decision: `{"id": "<session id>", "kind": "decision", "body": "Archive is a flag, not a separate table, so restore is a single update"}`

## Finding work

`{{ mcp_tool_task_find }}` lists tasks by default. Filter with `kind: "session"`, `status`, `session_id`, `blocked` or `flagged`; `text` switches to ranked search (`mode`: fts, semantic or hybrid). Continue a page with the returned `cursor`. Recall earlier decisions whenever a new doubt comes up, not only at the start: `{{ mcp_tool_search }}` with `kinds: ["task", "session"]` and `sort: "timeline"` shows what was worked on when.

## References and commits

{% include "shared/references/agent-contract.md" %} {% include "shared/references/agent-example.md" %}
{% include "shared/references/query-contract.md" %}
Set `commit` only after an authorized commit succeeded, with the full `git rev-parse HEAD` ID; this also applies to completed tasks.
