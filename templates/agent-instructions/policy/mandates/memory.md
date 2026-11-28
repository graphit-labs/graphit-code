
# Memory
Before answering a question about the system or a past decision, and when capturing guidance, corrections or discoveries, read `{{ skill_name_memory }}` if it is not in context; then use its {{ brand_display }} MCP tools. Search with `{{ mcp_tool_memory_search }}`.
Capture as it happens: a correction or stated preference (`correction`, `convention`), a decision and its reason (`decision`), a non-obvious discovery (`fact`), a procedure that worked (`skill`), an unresolved conflict (`tension`). Update the existing subject before creating a new one; both use `{{ mcp_tool_memory_save }}`. {% if mandate_audience | default("") == "delegate" -%}Write only what your role allows.{%- else -%}From the coordinator, batch decided items into one brief for the Scribe role.{%- endif %}
{% include "shared/references/agent-mandate.md" %}
