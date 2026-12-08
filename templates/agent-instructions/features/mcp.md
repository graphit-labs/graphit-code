{#- A Graphit feature run by an agent connected over MCP, with no CLI started: the agent does
    the job itself with the Graphit tools. The job text is shared with features/cli.md. -#}
{% include "features/" ~ job ~ ".md" %}

{% if job == "dream" -%}
## How to do it with the Graphit tools

1. List the project's memories with `graphit_memory_search` (no `text`; page through all of them) and read each body with `graphit_memory_get`.
2. Decide the actions under the rules above.
3. Call `graphit_dream_apply` once with `{"project": "{{ project_id }}", "actions": [...]}`. Graphit validates every action against the current revisions, rejects the whole proposal on any error and applies it otherwise; it answers with what it did. Send `{"actions": []}` when no change is justified.
{%- elif job == "answer-refine" -%}
## How to do it with the Graphit tools

1. Read the Answer with `graphit_answer_get` (`id: "{{ answer_id }}"`, `scope: "{{ answer_scope }}"`, `thread: true`).
2. Check its claims against the code and docs with the read tools.
3. Save the change with `graphit_answer_save`: the `id`, the `scope`, the `revision` you read, {% if quote %}`replacement: {"quote": {"text": "<the selected passage>"}, "text": "<its new text>"}`{% else %}the whole new `document`{% endif %} and `note` set to the request. Skip this step when the Answer stays as it is.
4. Tell the user what you changed and why, or answer their question.
{%- else -%}
## How to do it with the Graphit tools

Use the Graphit tools only, and only to read. `graphit_projects` lists the projects you may pass as `project`, including installed contexts and remote Broker projects. Start with `graphit_search`: one ranked search over tasks, sessions, memory, Answers, docs and code; then open the hits with each module's tools.
{% if question %}
Question: {{ question }}
{% endif %}
{%- endif %}
