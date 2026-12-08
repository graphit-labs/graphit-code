# {{ brand_display }} Knowledge

Knowledge is the project's maintained documentation: Markdown under {% if publication_scope | default("project") == "global" %}the docs directory of the active PROJECT (its project skill, from `{{ mcp_tool_module_skill }}` with `module: knowledge`, names it){% else %}`{{ docs_dir }}/`{% endif %}, indexed into a searchable wiki and organized by business domain and reader goal. It changes in the same work unit as the behaviour it describes, because a page that drifts from the code misleads every later reader. Task holds plans and results, AST shows what the code does, Memory holds durable lessons.

{% include "shared/persistence-boundary.md" %}

## Workflow

Find the pages that cover the question, read them, and check what they say against the code with AST. When you change code, update the affected pages in the same unit; when you change a page, verify its claims in the code. Write pages for a reader who has no access to this conversation: what they can do, how, with examples. See [references/documentation-design.md](references/documentation-design.md) for structure and placement, and [references/worked-domain.md](references/worked-domain.md) for a worked case.

## Tools

| Need | Tool |
| --- | --- |
| Find pages together with the code, memories and tasks on the topic | `{{ mcp_tool_search }}` |
| Find pages by topic (`mode`: fts, semantic or hybrid) | `{{ mcp_tool_knowledge_search }}` |
| Read a page by `slug`, or by its source `path`; `lines` limits the range | `{{ mcp_tool_knowledge_get }}` |
| List pages (`view: heads`), lint findings (`lint`) or recent syncs (`log`) | `{{ mcp_tool_knowledge_list }}` |
| Follow a page's links, or find what links to it | `{{ mcp_tool_references }}` with `kind: "knowledge"` |

Pages are written with your native file tools and indexed automatically.

## Examples

- Search: `{"query": "archive a project", "limit": 5}`
- Read: `{"slug": "<slug from search>"}` or `{"path": "docs/guides/projects.md", "lines": {"start": 1, "end": 40}}`
- Lint: `{"view": "lint"}`

## References

{% include "shared/references/knowledge-contract.md" %} Ordinary Markdown links between pages are tracked separately.
