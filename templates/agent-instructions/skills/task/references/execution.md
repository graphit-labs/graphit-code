# Execution

1. Pick a ready task: `{{ mcp_tool_task_find }}` `{"session_id": "<session id>", "status": "open", "blocked": false}`.
2. Start it: `{{ mcp_tool_task_save }}` `{"id": "<task id>", "status": "in_progress"}`.
3. Work, then note progress with `{{ mcp_tool_task_note }}` at each meaningful outcome; it replaces the previous progress. Record decisions, problems and lessons as comments (`kind`: decision, problem, lesson, note or knowledge) so they stay in the history.
4. Check the acceptance criteria against results you observed: tests run, behaviour checked, docs consistent with the code.
5. Finish it: `{"id": "<task id>", "status": "completed"}`. After an authorized commit, set `commit` to the full commit ID.

If the work turns out different from the plan, update the task before continuing. A delegate works only on the task it was given, and reports back instead of closing coordination work.
