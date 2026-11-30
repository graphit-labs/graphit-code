# Discovery cases

## A neighbouring project is named

"Check how the billing service validates invoices." {% if skill_audience | default("") == "role" %}A role reads only its own project, so search{% else %}Call `{{ mcp_tool_projects }}` `{"query": "billing"}`. With a local match, use its id as `project` on `{{ mcp_tool_ast_search }}` and `{{ mcp_tool_knowledge_search }}`. Without one, search{% endif %} the published projects (`{{ mcp_tool_hub_search }}` `{"remote": true, "query": "billing"}`); a published AST or Knowledge library can then be installed and read as `project: "<id>@<version>"`.

## The engineer wants a shared artifact

"Install the platform team's release skill." Find the producer with `{"remote": true, "query": "platform"}`, list its skills with `{"remote": true, "producer": "<project id>", "type": "skill"}`, compare the descriptions and versions of the hits, and install the obvious fit with `{{ mcp_tool_hub_install }}` (`action: "install"`); ask only when the choice is genuinely ambiguous. Read it with `{{ mcp_tool_hub_read }}` before following it.

## Updating or removing

`action: "update"` moves an installed artifact to a newer release (or the `version` given). `action: "remove"` removes the installation and preserves files the engineer changed. If a mutation fails, read the artifact's current state with `{{ mcp_tool_hub_search }}` before explicitly running the operation again, because files may already have changed.

## A miss

An empty result covers only what was searched: say which scope (local, installed, remote producer) you covered. A service or authentication error is not an empty result.
