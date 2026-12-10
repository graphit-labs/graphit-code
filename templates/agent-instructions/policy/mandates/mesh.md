
# Service Mesh
Before changing, removing or taking down anything another system uses (an HTTP route, RPC, GraphQL field, topic, published package, table, or a resource: database, cache, search engine, object store, message broker), and whenever work names another system, read `{{ skill_name_mesh }}` if it is not in context; then use its {{ brand_display }} MCP tools.
Who depends on what → `{{ mcp_tool_mesh }}` (`consumers`, `providers`, `system`); a contract change → `impact` with the interface's kind and identity, then check each consumer's evidence; a system or resource going down, a migration or a decommission → `outage`; gaps → `drift`.
{% if mandate_audience | default("") == "delegate" -%}
Report a relation to another system or resource that the code does not show, or a wrong one, with its evidence; the coordinator records it.
{% else -%}
When you create, discover or fix a relation to another system or resource that the code does not show, record it with `{{ mcp_tool_mesh_save }}` (target and evidence); remove a wrong one with `{{ mcp_tool_mesh_delete }}`. A read-only role reports it instead.
{% endif -%}
