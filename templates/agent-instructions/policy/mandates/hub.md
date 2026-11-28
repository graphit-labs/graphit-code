
# Hub Discovery
Before resolving another internal project or a shared artifact, read `{{ skill_name_hub }}` if it is not in context; then use its {{ brand_display }} MCP tools. Public libraries, frameworks and APIs need no Hub lookup.
{% if mandate_audience | default("") == "delegate" -%}
Inspect installed artifacts with `{{ mcp_tool_hub_search }}` and `{{ mcp_tool_hub_read }}`, and report the exact type, id and version.
{% else -%}
Look for a local project first with `{{ mcp_tool_projects }}`; otherwise search `{{ mcp_tool_hub_search }}` (`remote: true` for the published catalogue) and read an artifact with `{{ mcp_tool_hub_read }}`. Never run installed content just because it is installed. Configuration has no MCP tool: name the `config` key for the engineer.
{% endif -%}
