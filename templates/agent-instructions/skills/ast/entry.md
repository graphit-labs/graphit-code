# {{ brand_display }} AST

AST is the indexed graph and source of a project: files, entities (functions, methods, types), their relationships (calls, references, implementations where indexed) and stored metrics such as cyclomatic complexity. Use it first to find, read and analyse code: one graph query replaces many speculative file reads and gives anchors others can reuse. Edit, build, test and use Git with your native tools.

{% include "shared/persistence-boundary.md" %}

## Workflow

Known file → read it with source. Unknown location → search, then read the hits. Callers, callees or the impact of a change to one symbol → reach from its key and label. Other structure → read the schema once, then query. For another project or an installed code context, pass `project` (id, name, directory or `id@version`) instead of grepping outside the checkout. Save repository-relative paths and symbol names in tasks and docs, never machine paths. Once AST has located the code, native reads for patching are fine. For a full impact assessment, read [references/impact-assessment.md](references/impact-assessment.md).

## Tools

| Need | Tool |
| --- | --- |
| Read a file, a line range, one entity or the lines matching a pattern | `{{ mcp_tool_ast_source }}` |
| Find code by name (`mode: fts`) or concept (`semantic`, `vector`, `hybrid`) | `{{ mcp_tool_ast_search }}` |
| Labels, properties and relationships of the graph (`sample: true` adds rows) | `{{ mcp_tool_ast_schema }}` |
| Callers (`incoming`), callees (`outgoing`) or impact (`depth` > 1) of one entity, nearest first | `{{ mcp_tool_ast_reach }}` |
| Definitions, metrics and other structure (readonly Cypher) | `{{ mcp_tool_ast_query }}` |
| Page the neighbours of one node over one relationship | `{{ mcp_tool_ast_neighborhood }}` |
| Other systems: what this one calls, publishes, links or reads, who depends on it, impact and drift | `{{ mcp_tool_mesh }}` |
| Record a cross-system relation, alias or false positive in `.graphit/mesh.yaml` | `{{ mcp_tool_mesh_save }}`, `{{ mcp_tool_mesh_delete }}` |

## Examples

- Search: `{"query": "ParseOrder", "mode": "fts", "limit": 5}`
- Read lines: `{"path": "src/orders.go", "lines": {"start": 40, "end": 85}}`
- Read an entity: `{"path": "src/orders.go", "entity": "ParseOrder"}`
- Grep one file: `{"path": "src/orders.go", "pattern": "return err"}`
- Callers: `{"key": "<entity_key>", "label": "Function"}`
- Impact, two hops: `{"key": "<entity_key>", "label": "Function", "direction": "incoming", "depth": 2}`
- Neighbours: `{"key": "<uid>", "label": "Function", "direction": "incoming", "limit": 20}`

## Service mesh

The mesh is read from every project's code, manifests and API contracts (HTTP routes and calls, gRPC, GraphQL, topics, packages, SQL tables) and resolved across projects and versions; the Broker keeps the complete one. Identities look like `GET /orders/{}`, `shop.v1.OrderService/*`, `query.order`, `kafka:orders.created`, `npm:left-pad`, `sql:orders`.

- Before changing such an interface: `{"operation": "impact", "kind": "http", "identity": "GET /orders/{}"}`, then read the consumers that matter.
- Who calls this system: `{"operation": "consumers"}`; what it needs: `{"operation": "providers"}`; broken or unknown links: `{"operation": "drift"}`.
- When you add or fix a call the extractors cannot see (a URL built at runtime, a queue named in configuration): `{"side": "consumes", "kind": "http", "identity": "POST /refunds", "target": "payments", "evidence": [{"path": "src/refund.rs", "line": 42}], "note": "why"}`. An alias the system answers to: `{"side": "alias", "identity": "orders-svc"}`. A wrong extracted item: `{"side": "ignore", "kind": "database", "identity": "sql:tmp_*"}`. The file is committed with the code.

## Query recipes

Use only labels and properties the schema returns (`Function` may be `Method` in your graph). Pass values as `params`.

```cypher
// Definition and complexity
MATCH (f:Function) WHERE f.name = $name AND f.path = $path
RETURN f.uid, f.path, f.line_number, f.end_line, f.cyclomatic_complexity LIMIT 5
// Test callers (reach lists all callers; filter here by the project's test naming)
MATCH (caller)-[:CALLS]->(f:Function) WHERE f.entity_key = $key AND caller.path ENDS WITH '_test.go'
RETURN DISTINCT caller.name, caller.path LIMIT 20
// Files by suffix
MATCH (f:File) WHERE f.relative_path ENDS WITH 'orders.go' RETURN f.relative_path LIMIT 10
```

Call as `{"cypher": "<statement>", "params": {"name": "ParseOrder", "path": "src/orders.go"}}`. In relationship queries, return properties of one endpoint and use `RETURN DISTINCT`. No rows means no indexed match, not unused code: dynamic dispatch and implicit interfaces are not always edges. Indexing runs automatically after changes; if the graph looks stale, say so rather than guess.
