# Planning

Plan after investigating: read the relevant code (AST), docs (Knowledge), lessons (Memory) and earlier tasks first, so the plan rests on what exists.

- One task per deliverable outcome that can be verified on its own. A single umbrella task is not a plan.
- `description` says what changes and why, for a reader without this conversation; `acceptance` lists observable results (behaviour, tests that must pass, docs updated).
- `depends_on` orders the tasks; a task is ready when all its dependencies are completed. `parent_id` groups subtasks under a larger outcome.
- `task_type` (default `task`) and `priority` (default 2) are optional; `schedule` holds optional dates.
- Put the overall approach and the trade-offs in the session's `strategy`, not in every task.

When the scope changes, update the affected tasks (`{{ mcp_tool_task_save }}` with their `id`), cancel the ones that no longer apply and add the new ones, before continuing.
