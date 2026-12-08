# {{ brand_display }} Hub

Hub answers two questions: where is another project of this ecosystem (the local cluster first, then the published catalogue), and which shared artifact to use: skills, agents, rules, commands, workflows, MCP servers (configurations, or Python servers run through uv), languages, powers, Git hooks, or AST and Knowledge libraries. Public libraries, frameworks and APIs need no Hub lookup; use their official docs.

{% include "shared/persistence-boundary.md" %}

## Workflow

{% if skill_audience | default("") == "role" %}A role works in its own project only: search the published catalogue, pick the artifact, then read it. Installing never means running: read runnable content before using it.{% else %}Look for a named project locally with `{{ mcp_tool_projects }}` and explore it by passing its id or directory as `project` to the AST and Knowledge tools. Without a local match, search the published catalogue, pick the artifact, install it if the engineer wants it, then read it. Installing never means running: read runnable content before using it.{% endif %} See [references/discovery-cases.md](references/discovery-cases.md) for worked cases.

## Tools

| Need | Tool |
| --- | --- |
{% if skill_audience | default("") != "role" %}| Local projects of the cluster | `{{ mcp_tool_projects }}` |
{% endif %}| List installed artifacts, or search the catalogue with `remote: true` | `{{ mcp_tool_hub_search }}` |
| Read an installed artifact's manifest, or one of its files (`path`) | `{{ mcp_tool_hub_read }}` |
| Install, update or remove an artifact | `{{ mcp_tool_hub_install }}` |

Publishing, syncing, local installs and forgetting are CLI operations (`graphit hub ...`) for the engineer. {{ brand_display }} configuration has no MCP tool: name the `config` key for the engineer.

## Examples

- Find published projects by name prefix: `{"remote": true, "query": "billing"}`; then list one producer's artifacts: `{"remote": true, "producer": "<project id>", "type": "skill"}`
- Read: `{"type": "skill", "id": "<id>", "path": "SKILL.md"}`
- Install: `{"action": "install", "type": "skill", "id": "<id>", "producer": "<producer>", "version": "1.2.0"}`
- Remove: `{"action": "remove", "type": "skill", "id": "<id>"}`

A Git hook artifact (`<name>.<event>.sh`, a shell script, or `<name>.<event>.md`, instructions the default agent checks each change against, e.g. `lint.pre-commit.sh`) runs on every matching Git event once installed, and an MCP server artifact (a Python server run through uv) starts with the agents' next session: confirm with the engineer before installing either. A power installs a set of other artifacts together; its members stay while it is installed. Artifacts a Broker requires, or that an installed power lists, cannot be removed (`required_by_broker`, `required_by_power`).

Record the resolved project, producer, artifact id and version in the task.
