# {{ brand_display }} Memory

Memory holds what future work needs and cannot cheaply rediscover: decisions and their reasons, conventions, corrections, verified facts and procedures that worked. Task holds current progress; Knowledge holds maintained documentation. Project memories belong to the project version; `scope: "user"` reaches your private user memories.

{% include "shared/persistence-boundary.md" %}

## Workflow

Reuse the mandatory memories the session hook delivered. When a question about the system or a past decision comes up, search, read the hits that matter, and compare them with the current code: a memory that contradicts the code is a finding, not a rule. When something worth keeping happens (a correction, a decision, a discovery, a procedure that finally worked), save it right away, updating the existing subject instead of adding a near-duplicate. See [references/durable-context.md](references/durable-context.md) for what to keep and how to write it.

## Tools

| Need | Tool |
| --- | --- |
| Search by text, or list with filters (omit `text`) | `{{ mcp_tool_memory_search }}` |
| Read one memory (`history: true` adds the last 50 events) | `{{ mcp_tool_memory_get }}` |
| Create (no `id`) or update (`id`; absent fields are kept) | `{{ mcp_tool_memory_save }}` |
| Delete one memory | `{{ mcp_tool_memory_delete }}` |

Filters: `classification`, `tag`, `mandatory`, `important`, `deleted`, plus `mode` (fts, semantic or hybrid) for text search. Saves return `{id, revision}`; the last write wins. Writes are available only to roles that hold them; elsewhere, hand decided items to the Scribe role.

## Examples

- Search: `{"text": "webhook retries", "limit": 5}`
- Create: `{"title": "Webhooks are retried by the queue, not the handler", "body": "The handler must stay idempotent: the queue redelivers on timeout (decided in session <id>).", "classification": "decision", "tags": ["webhooks"]}`
- Update: `{"id": "<memory id>", "body": "<full new body>"}`
- Delete: `{"id": "<memory id>"}`

{% include "shared/references/agent-contract.md" %}
