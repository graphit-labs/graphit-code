
# Service Mesh
The service mesh is yours to keep current: each system's mesh file, committed with its code, records what this system provides and what it consumes from other systems and resources, and nothing else maintains it. Read `{{ skill_name_mesh }}` if it is not in context; then use its {{ brand_display }} MCP tools.
Whenever you write, edit, review or read code that provides or uses something across a system boundary (an HTTP route or client, RPC, GraphQL field or operation, topic producer or consumer, a table another system reads, an internal package, a database, cache, search engine, object store or message broker, an outside API), make the mesh match it in the same change: add what is new, update what moved, delete what is gone. When the mesh of the system you work in is empty or misses the area you touch, map it as you go.
Never give a known system a second name: find the system with `{{ mcp_tool_mesh }}` `lookup` before naming it, point at the registered one, and when a save is refused as similar, pick a candidate or confirm it is different only after checking.
Before changing or removing an interface another system uses → `{{ mcp_tool_mesh }}` `impact`, then read each consumer's evidence; before taking a system or resource down or migrating it → `outage`.
{% if mandate_audience | default("") == "delegate" -%}
Report each relation to add, update or remove with its evidence (file and line) and the system it points at; the coordinator records it.
{% else -%}
Record with `{{ mcp_tool_mesh_save }}` (evidence: the file and line) and remove with `{{ mcp_tool_mesh_delete }}`. A read-only role reports the change instead.
{% endif -%}
