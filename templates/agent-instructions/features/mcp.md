{#- A Graphit feature run by an agent connected over MCP, with no CLI started: the agent does
    the job itself with the Graphit tools. The job text is shared with features/cli.md. -#}
{% include "features/" ~ job ~ ".md" %}

{% if job == "dream" -%}
## How to do it with the Graphit tools

1. List the project's memories with `graphit_memory_search` (no `text`; page through all of them) and read each body with `graphit_memory_get`.
2. Decide the actions under the rules above.
3. Call `graphit_dream_apply` once with `{"project": "{{ project_id }}", "actions": [...]}`. Graphit validates every action against the current revisions, rejects the whole proposal on any error and applies it otherwise; it answers with what it did. Send `{"actions": []}` when no change is justified.
{%- elif job == "ask-docs" -%}
## How to do it with the Graphit tools

The project is `{{ project_id }}`.{% if slugs %} Answer from these pages: {{ slugs | join(", ") }}; read each with `graphit_knowledge_get`.{% else %} Find the pages with `graphit_knowledge_search` (or list them with `graphit_knowledge_list`) and read the best ones with `graphit_knowledge_get`.{% endif %}

Question: {{ question }}
{%- else -%}
## How to do it with the Graphit tools

Use the Graphit tools only, and only to read. `graphit_projects` lists the projects you may pass as `project`, including installed contexts and remote Broker projects.
{% if question %}
Question: {{ question }}
{% endif %}
{%- endif %}
