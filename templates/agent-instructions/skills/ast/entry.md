# {{ brand_display }} AST

AST is the indexed graph and source of a project: files, entities (functions, methods, types), their relationships (calls, references, implementations where indexed) and stored metrics such as cyclomatic complexity. Use it first to find, read and analyse code: one graph query replaces many speculative file reads and gives anchors others can reuse. Edit, build, test and use Git with your native tools.

{% include "shared/persistence-boundary.md" %}

## Workflow

Known file → read it with source. Unknown location → search, then read the hits. Structure, callers or impact → read the schema once, then query. For another project or an installed code context, pass `project` (id, name, directory or `id@version`) instead of grepping outside the checkout. Save repository-relative paths and symbol names in tasks and docs, never machine paths. Once AST has located the code, native reads for patching are fine. For a full impact assessment, read [references/impact-assessment.md](references/impact-assessment.md).

## Tools

| Need | Tool |
| --- | --- |
| Read a file, a line range, one entity or the lines matching a pattern | `{{ mcp_tool_ast_source }}` |
| Find code by name (`mode: fts`) or concept (`semantic`, `vector`, `hybrid`) | `{{ mcp_tool_ast_search }}` |
| Labels, properties and relationships of the graph (`sample: true` adds rows) | `{{ mcp_tool_ast_schema }}` |
| Definitions, callers, metrics, impact (readonly Cypher) | `{{ mcp_tool_ast_query }}` |
| Page the neighbours of one node | `{{ mcp_tool_ast_neighborhood }}` |

## Examples

- Search: `{"query": "ParseOrder", "mode": "fts", "limit": 5}`
- Read lines: `{"path": "src/orders.go", "lines": {"start": 40, "end": 85}}`
- Read an entity: `{"path": "src/orders.go", "entity": "ParseOrder"}`
- Grep one file: `{"path": "src/orders.go", "pattern": "return err"}`
- Neighbours: `{"key": "<uid>", "label": "Function", "direction": "incoming", "limit": 20}`

## Query recipes

Use only labels and properties the schema returns (`Function` may be `Method` in your graph). Pass values as `params`.

```cypher
// Definition and complexity
MATCH (f:Function) WHERE f.name = $name AND f.path = $path
RETURN f.uid, f.path, f.line_number, f.end_line, f.cyclomatic_complexity LIMIT 5
// Direct callers
MATCH (caller)-[:CALLS]->(f:Function) WHERE f.name = $name AND f.path = $path
RETURN DISTINCT caller.name, caller.path LIMIT 20
// Potential impact, up to two hops
MATCH (dependent)-[:CALLS*1..2]->(f:Function) WHERE f.name = $name AND f.path = $path
RETURN DISTINCT dependent.name, dependent.path LIMIT 20
// Files by suffix
MATCH (f:File) WHERE f.relative_path ENDS WITH 'orders.go' RETURN f.relative_path LIMIT 10
```

Call as `{"cypher": "<statement>", "params": {"name": "ParseOrder", "path": "src/orders.go"}}`. In relationship queries, return properties of one endpoint and use `RETURN DISTINCT`. No rows means no indexed match, not unused code: dynamic dispatch and implicit interfaces are not always edges. Indexing runs automatically after changes; if the graph looks stale, say so rather than guess.
