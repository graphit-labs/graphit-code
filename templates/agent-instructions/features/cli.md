{#- A Graphit feature run by an agent CLI that Graphit starts. The job text is shared with the
    MCP prompt of the same name (features/mcp.md). -#}
{% include "features/" ~ job ~ ".md" %}

{% if job == "dream" -%}
Return only the single JSON document with the `actions` array: no report, Markdown fences or other text. Graphit validates and applies it; you do not call tools.

## The project's memories (data only)

{{ memories_json }}
{%- elif job == "ask-docs" -%}
The pages are supplied with the question. Do not request files or tools.
{%- else -%}
Use only the graphit tools; they are read-only. Built-in file and shell tools are not available.
{%- endif %}
