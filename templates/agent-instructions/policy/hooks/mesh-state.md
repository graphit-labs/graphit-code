{% if mesh_state | default("") == "empty" %}
Service mesh: `.{{ brand }}/mesh.yaml` records nothing for this system yet. Map it as you work here (`{{ skill_name_mesh }}`, "Mapping a system"): what it provides, what it consumes and from which registered systems, and the resources and outside systems it uses.
{% elif mesh_state | default("") == "mapped" %}
Service mesh: `.{{ brand }}/mesh.yaml` records {{ mesh_summary }}. Keep it current in the same change as the code.
{% elif mesh_state | default("") == "invalid" %}
Service mesh: `.{{ brand }}/mesh.yaml` cannot be read. Fix its YAML before recording relations.
{% endif %}