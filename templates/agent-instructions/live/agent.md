{{ agent_body }}

{% for rule in rules %}
{{ rule }}
{% endfor %}

Use these read-only Graphit Live tools for the selected project and Knowledge:
{% for tool in live_knowledge_tools %}
- {{ tool }}
{% endfor %}
Knowledge calls may omit `project` to read the Live project. `graphit_projects` lists the selected contexts.

{% if live_ast_tools %}
Code tools for the selected code contexts:
{% for tool in live_ast_tools %}
- {{ tool }}
{% endfor %}
Pass the context as `project` (`id@version` from `graphit_projects`) unless only one code context is selected. Never read another project.
{% endif %}
