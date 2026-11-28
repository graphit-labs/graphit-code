# Worked example: one feature

Request: "Let users archive a project and restore it later."

Session (`{{ mcp_tool_task_save }}`):

```json
{"kind": "session", "title": "Archive and restore projects", "description": "Users can archive a project, which hides it from the project list, and restore it later. Archived data is kept.", "strategy": "Add an archived flag to the project record, filter it in list queries, then expose archive and restore in the API and UI."}
```

Tasks, in dependency order:

```json
{"kind": "task", "session_id": "<session id>", "title": "Store the archived flag", "description": "Add `archived` to the project record and exclude archived projects from list queries.", "acceptance": ["Archived projects are not listed", "Store tests cover the filter"]}
```

```json
{"kind": "task", "session_id": "<session id>", "depends_on": ["<flag task id>"], "title": "Archive and restore endpoints", "description": "POST /projects/{id}/archive and /restore toggle the flag.", "acceptance": ["Both endpoints are tested", "The API guide documents them"]}
```

Progress after the first task:

```json
{"id": "<flag task id>", "body": "Flag added, list queries filter it, store tests pass.", "next_step": "Start the endpoints task"}
```
