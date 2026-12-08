# {{ brand_display }} Memory

Memory holds what future work needs and cannot cheaply rediscover: decisions and their reasons, conventions, corrections, verified facts and procedures that worked. Task holds current progress; Knowledge holds maintained documentation. Project memories belong to the project version; `scope: "user"` reaches your private user memories.

{% include "shared/persistence-boundary.md" %}

## Workflow

Reuse the mandatory memories the session hook delivered. When a question about the system or a past decision comes up, search, read the hits that matter, and compare them with the current code: a memory that contradicts the code is a finding, not a rule. When something worth keeping happens (a correction, a decision, a discovery, a procedure that finally worked), save it right away, updating the existing subject instead of adding a near-duplicate. See [references/durable-context.md](references/durable-context.md) for what to keep and how to write it.

## Tools

| Need | Tool |
| --- | --- |
| Recall across every module at once (memories, Answers, tasks, sessions, docs, code) | `{{ mcp_tool_search }}` |
| Search by text, or list with filters (omit `text`) | `{{ mcp_tool_memory_search }}` |
| Read one memory (`history: true` adds the last 50 events) | `{{ mcp_tool_memory_get }}` |
| Create (no `id`) or update (`id`; absent fields are kept) | `{{ mcp_tool_memory_save }}` |
| Delete one memory | `{{ mcp_tool_memory_delete }}` |

Filters: `classification`, `tag`, `mandatory`, `important`, `deleted`, plus `mode` (fts, semantic or hybrid) for text search. Saves return `{id, revision}`; the last write wins. Writes are available only to roles that hold them; elsewhere, hand decided items to the Scribe role.

## Answers

An Answer is a saved explanation: a question and its Markdown answer, with every revision kept. Completed Live search turns become the user's Answers; agents and people save more. Answers are the user's own by default (`scope: "user"`); `scope: "project"` reads the ones shared with the project. Search them before researching a question again, and confirm what you reuse against the code: an Answer is an earlier explanation, not a rule.

| Need | Tool |
| --- | --- |
| Search by text, or list the latest (omit `text`) | `{{ mcp_tool_answer_search }}` |
| Read one (`thread: true` adds the question and refinements, `history: true` every revision) | `{{ mcp_tool_answer_get }}` |
| Keep an explanation (`question`, `document`), or fix one (`id` with a whole `document` or a `replacement` of a quoted passage) | `{{ mcp_tool_answer_save }}` |
| Delete one; its history is kept | `{{ mcp_tool_answer_delete }}` |
| List your Answers' share state, share one with the project, or take a shared one back | `{{ mcp_tool_answer_share }}` |

Save when the user asks to keep or correct an explanation, not by default. A change passes the `revision` you read; a stale one is refused (`answer_changed`), so read again and retry. Share only when the user asks: sharing moves the Answer into the project, and only its sharer may unshare it. Roles keep project Answers only and cannot share.

- Keep: `{"question": "How are refunds retried?", "document": "The queue redelivers ..."}`
- Fix a passage: `{"id": "<answer id>", "revision": 3, "replacement": {"quote": {"text": "three times"}, "text": "five times"}, "note": "retry count changed"}`
- Share: `{"operation": "share", "id": "<answer id>"}`

## Examples

- Recall everywhere: `{"text": "webhook retries", "since": "30d", "sort": "recent"}` with `{{ mcp_tool_search }}`
- Search: `{"text": "webhook retries", "limit": 5}`
- Create: `{"title": "Webhooks are retried by the queue, not the handler", "body": "The handler must stay idempotent: the queue redelivers on timeout (decided in session <id>).", "classification": "decision", "tags": ["webhooks"]}`
- Update: `{"id": "<memory id>", "body": "<full new body>"}`
- Delete: `{"id": "<memory id>"}`

{% include "shared/references/agent-contract.md" %}
