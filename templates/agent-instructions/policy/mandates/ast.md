
# AST Code Exploration
Before locating or reading code or assessing impact, including before native grep, glob, file reads or symbol navigation, read `{{ skill_name_ast }}` if it is not in context; then use its {{ brand_display }} MCP tools.
Known file → `{{ mcp_tool_ast_source }}`; unknown location → `{{ mcp_tool_ast_search }}`; callers, callees and impact of a symbol → `{{ mcp_tool_ast_reach }}`; definitions, metrics and other structure → `{{ mcp_tool_ast_schema }}` once, then `{{ mcp_tool_ast_query }}`. For another project pass `project` instead of grepping outside the checkout. Native reads are fine for patching once AST located the code. Impact on other systems → the Service Mesh rule.
