# Designing documentation

## Start from the reader

Before writing, find what exists: search the domain, read its index page, and check the code with AST. Decide who reads the page (user, operator or developer) and what they want to do. One page answers one reader goal.

## Structure

- User guides: what the feature does, how to use it, with real examples (commands, requests, screens) and the common problems.
- Reference: exact commands, options, fields and errors, generated from or checked against the code.
- Architecture: how the parts fit together, briefly. Do not restate the code or list internal invariants.

Place each page under its domain in the docs directory, link it from the domain index, and set frontmatter `previous`/`next` where the page is a step in a reading path. Keep page slugs stable; a moved page breaks links.

## Keep it true

For every work unit, check both directions: changed behaviour has an updated page, and every changed claim in a page is backed by code. Delete text that describes removed behaviour instead of marking it deprecated. Run `{{ mcp_tool_knowledge_list }}` with `view: "lint"` to find broken links and orphan or stale pages.
