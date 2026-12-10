---
title: "Knowledge"
description: "Turn project documentation into a searchable wiki: search, read, lint and export."
---

# Knowledge

Knowledge turns the documentation you already maintain into a searchable wiki for agents and
people. It reads the `docs/` folder and the root README, keeps each page's source path and links,
and updates pages as you edit files. Your files are never rewritten.

## What gets indexed

| Setting | Default |
|---|---|
| `knowledge.docs_dir` | `docs` |
| `knowledge.include_readme` | `true` |
| `knowledge.extensions` | `md,markdown,mdx,txt,adoc,rst,puml,plantuml,yaml,yml,json,proto,graphql,gql,wsdl,xml` |

Exclude files with `.wikiignore` (`.gitignore` syntax); Git's ignore rules apply too
([configuration](configuration.md)). Optional front matter sets a page's title,
summary and a stable slug (`id`):

```markdown
---
title: "Payments retry policy"
description: "When and how failed charges are retried."
---
```

## Search and read

```bash
graphit knowledge search "retry policy"
graphit knowledge search "how are refunds handled" --mode hybrid --limit 5
graphit knowledge get <slug>
graphit knowledge get --path docs/payments/retries.md --start 1 --end 60
```

Search returns slugs; `get` reads a page by slug or by source path, whole or a line range. Modes:
`fts` (default, no model), `semantic`, `hybrid` (see [AI models](ai-models.md)). A semantic hit
also names its best-matching section (`section`, the heading's anchor) when that is not the page's
opening text.

## Keep documentation healthy

```bash
graphit knowledge list                    # pages (heads)
graphit knowledge list --view lint        # missing titles, broken links, orphans, stale pages
graphit knowledge list --view log         # recent page updates
graphit references <slug> --kind knowledge --direction incoming   # who links here
```

## Questions about the docs

To ask a question, use **Live search** in the web UI (*Ask in Live search* on the Docs page): your
default agent reads the project's docs together with its code, memories and tasks, read-only, and
cites the pages it used (see [Daemon and web UI](daemon-and-ui.md#the-web-ui) and
[Agent integration](agents-integration.md#headless-runs-live-search-dream-and-role-runs)). An agent
connected over MCP can run the same job itself with the `live-search` prompt.

## Export

```bash
graphit knowledge export --output docs.pkg                   # installable package (default)
graphit knowledge export --format markdown --output ./wiki-md
graphit knowledge export --format obsidian --output ./vault
graphit knowledge export --format okf --output ./okf
```

A package can be published to the [Hub](hub.md) so other projects can search your docs without
cloning the repository.

## In the web UI

**Docs** shows the wiki: pages grouped by folder, search across them, and each page rendered from
its markdown with links to other pages kept in the app. *Docs health* lists the lint findings
(missing metadata, broken links, orphan and stale pages). *Ask in Live search* opens Live search
for a question about them. Documentation installed from the Hub is listed under **Hub → Installed**.

![Docs reader showing an order fulfillment contract with steps, an error table and an example](../site/assets/code-knowledge.jpg)
