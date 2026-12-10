# Impact assessment

Use this when an investigation must become a decision, a plan or a handoff. A single lookup does not need it.

1. **Identify the symbol.** Find it by name and path and keep its `entity_key` and label. Read it with `{{ mcp_tool_ast_source }}` (`entity`).
2. **Trace consumers.** Reach its direct callers with `{{ mcp_tool_ast_reach }}`, then `depth: 2` only if a concrete risk remains; `outgoing` lists what it depends on. Read the callers that matter instead of trusting names.
3. **Cross system boundaries.** If the symbol serves or calls a route, RPC, GraphQL field, topic, table, published package or resource, follow `{{ skill_name_mesh }}`: ask `{{ mcp_tool_mesh }}` for its `impact`, or its `outage` when a system or resource goes away, and include the other systems, their versions and evidence in the report. Note the mesh entries the change adds, moves or removes, so the mesh is updated with it.
4. **Find the tests.** Pick the callers that follow the project's test naming (for example paths ending in `_test.go`) and check known suites; helpers and dynamic dispatch hide some.
5. **Compare with the docs.** Read the Knowledge pages that describe the behaviour and list each divergence as stale doc, code defect, missing test or open question.
6. **Report.** Conclusion first, then the affected files and symbols (repository-relative), the tests to run, the docs to update, and what remains uncertain. Put the plan in Task; save a reusable structural discovery in Memory.

Example result:

> **Conclusion:** `ParseOrder` (`src/orders.go`) has three direct callers; changing its error type affects the HTTP handler and the batch importer.
> **Tests:** `src/orders_test.go`, `src/import/import_test.go`.
> **Docs:** the API guide documents the old error message.
> **Uncertain:** the plugin loader calls it through an interface the graph does not resolve.
