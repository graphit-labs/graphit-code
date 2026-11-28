# Worked case: project lifecycle

A change adds archiving to projects. The docs live under `{{ docs_dir }}/`.

1. Find what exists: `{{ mcp_tool_knowledge_search }}` `{"query": "project lifecycle archive", "limit": 5}` returns `projects/index` and `projects/guides/manage`. Read both with `{{ mcp_tool_knowledge_get }}`.
2. Check the code: AST shows the new `archive` and `restore` endpoints and that archived projects are hidden from the list but still readable by id.
3. Update the guide `projects/guides/manage.md` with a short "Archive and restore" section:

   ```markdown
   ## Archive and restore

   Archive a project to hide it from the project list; its data is kept.

       POST /projects/{id}/archive
       POST /projects/{id}/restore

   An archived project can still be opened by its link.
   ```

4. Update the reference page that lists the project endpoints, and the domain index if a new page was added.
5. Run `{{ mcp_tool_knowledge_list }}` with `{"view": "lint"}` and fix any broken link.
6. Note on the task that docs and code agree, naming the pages changed.
