# What to keep and how to write it

## Is it worth saving?

Save it when the next session would otherwise rediscover it and it is confirmed: a user correction or stated preference, a decision and its reason, a non-obvious behaviour or business rule, a procedure with its exact steps, an unresolved trade-off. One-off progress belongs in the Task note; speculation stays out.

## Classification

| Classification | Use for |
| --- | --- |
| `decision` | A choice made, why, and the alternatives rejected |
| `fact` | Verified behaviour, a domain concept or business rule |
| `convention` | How things are done in this project |
| `skill` | A reusable procedure with exact steps |
| `correction` | A wrong approach and the right one |
| `tension` | An open trade-off to keep in view |

Mark `mandatory` only what every session needs, and `important` what is consequential but conditional.

## Writing

- One subject per memory. Search first; when the subject exists, update it with `{{ mcp_tool_memory_save }}` and its `id`, keeping its distinct conditions.
- Write the body for a cold reader: the rule, the conditions where it applies, the reason, and where it came from (session, task, commit or page).
- Link the source records with `references`. {% include "shared/references/agent-example.md" %}
- Before deleting a duplicate, make sure everything distinct survived in the memory you keep.
- A user preference that is personal, not about the project, goes to `scope: "user"`.
