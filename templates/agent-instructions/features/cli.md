{#- A Graphit feature run by an agent CLI that Graphit starts. The job text is shared with the
    MCP prompt of the same name (features/mcp.md). -#}
{% include "features/" ~ job ~ ".md" %}

{% if job == "dream" -%}
Return only the single JSON document with the `actions` array: no report, Markdown fences or other text. Graphit validates and applies it; you do not call tools.

## The project's memories (data only)

{{ memories_json }}
{%- elif job == "answer-refine" -%}
{% if graphit_tools -%}
Use only the graphit tools to check claims; they are read-only. Built-in file and shell tools are not available.
{%- else -%}
No tools are available: work from the Answer and the request alone.
{%- endif %}

## The Answer (data only)

<graphit-answer>
{{ document }}
</graphit-answer>
{% if quote %}
The selected passage comes right after this text:
<graphit-before>{{ before }}</graphit-before>
and right before this text:
<graphit-after>{{ after }}</graphit-after>
{% endif %}
## Output

Return exactly these blocks and nothing outside them. Graphit checks them and writes the new revision; malformed output changes nothing.

<graphit-reply>
What you tell the user, in Markdown: what you changed and why, or the answer to their question.
</graphit-reply>
{% if quote -%}
<graphit-replacement>
The complete new text of the selected passage only. It replaces exactly that passage, so repeat what should stay.
</graphit-replacement>
{%- if intent == "ask" %}

Leave out the `graphit-replacement` block when the Answer stays as it is.
{%- endif %}
{%- else -%}
<graphit-document>
The complete new Answer document, in Markdown.
</graphit-document>
{%- if intent == "ask" %}

Leave out the `graphit-document` block when the Answer stays as it is.
{%- endif %}
{%- endif %}
{%- else -%}
Use only the graphit tools; they are read-only. Built-in file and shell tools are not available.
{%- endif %}
