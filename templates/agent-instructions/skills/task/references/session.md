# Sessions

A session is one demand: the request in the user's terms, its scope and constraints, and the strategy. Its tasks are the plan; its progress says where the work stands.

## Find or open

1. List open sessions: `{{ mcp_tool_task_find }}` `{"kind": "session", "status": "in_progress"}` (also check `open`), or search them with `text`.
2. Read the candidate with `{{ mcp_tool_task_get }}`: description, strategy, progress and task heads.
3. Same demand, even after an interruption or compaction: continue it. Changed scope: update its description or strategy with `{{ mcp_tool_task_save }}` before the affected work. A different demand: create a new session.

The host's chat or thread ID is not a {{ brand_display }} session ID.

## Resume and hand off

The latest progress and its `next_step` are the resume point. Before stopping mid-work, note progress on the session with `{{ mcp_tool_task_note }}`: what is done, what is open, and the exact next step. A handoff needs nothing else; anyone can continue from the records.

## Close

Complete the session with `{"id": "<session id>", "status": "completed"}` once its tasks are completed or cancelled, with a final progress note that summarizes the outcome. For a withdrawn demand, cancel the open tasks one by one, then the session, and say why in a note.
