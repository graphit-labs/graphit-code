{% include "shared/agent-workflow.md" %}

For a neighbouring project, pass its id, name or checkout directory as `project`; persist project identity and repository-relative paths, never a machine path. Records follow the checked-out version (the Git branch).
{% include "shared/persistence-boundary.md" %}
Never push without the engineer's explicit request. The stop hook requests an index rescan; do not repeat it.
Delegate only when the user, a mandate or a loaded skill assigns bounded work: recall → `{{ role_name_scout }}`, impact review → `{{ role_name_tracker }}`, decided writes including Memory → `{{ role_name_scribe }}`. Brief the delegate fully (goal, session and task IDs, scope, expected output). If the host cannot run the role, do that role's work yourself.
