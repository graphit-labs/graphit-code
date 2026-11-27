---
title: "Knowledge"
description: "Compile project documentation into a searchable wiki, read and lint pages, ask questions and export."
---

# Knowledge

Knowledge turns the documentation you already maintain into a searchable wiki for agents and
people. It reads the `docs/` folder and the root README, keeps the original text with its source
path and links, and updates pages as you edit files. Your files are never rewritten.

## What gets indexed

| Setting | Default |
|---|---|
| `knowledge.docs_dir` | `docs` |
| `knowledge.include_readme` | `true` |
| `knowledge.extensions` | `md,markdown,mdx,txt,adoc,rst,puml,plantuml,yaml,yml,json,proto,graphql,gql,wsdl,xml` |

Exclude files with `.wikiignore` (same syntax as `.gitignore`). See [Configuration](configuration.md).

Optional front matter gives a page a title and summary:

```markdown
---
title: "Payments retry policy"
description: "When and how failed charges are retried."
---
```

## Search and read

```bash
graphit knowledge search "retry policy"
graphit knowledge search "how are refunds handled" --mode hybrid --top-k 5
graphit knowledge source <slug> --head 60
graphit knowledge source <slug> --pattern "backoff" --before 3 --after 10
```

Search returns page slugs; `source` reads the page by slug (not a file path), whole or in slices.
Search modes: `fts` (default, no model), `semantic`, `hybrid` — see [AI models](ai-models.md).

## Keep documentation healthy

```bash
graphit knowledge list --stale          # pages flagged as stale
graphit knowledge list --metadata-errors
graphit knowledge lint                  # whole corpus; exit 1 if issues are found
graphit knowledge lint --max-age-days 180
graphit knowledge log                   # history of page updates
graphit references knowledge --help     # links between pages, tasks and memory
```

## Ask

`knowledge ask` sends relevant pages to your agent CLI and returns its answer:

```bash
graphit knowledge ask --query "How do retries interact with idempotency keys?" \
  --retrieval hybrid --top-k 5 --model <model>
graphit knowledge ask --query "Summarize this page" --slug <slug> --model <model>
```

It uses the agent CLI configured in `ai.cli` (or your selected agent) and its account. See
[AI models](ai-models.md#completion-knowledge-ask-and-conversations).

## Export

```bash
graphit knowledge export --output docs.pkg                       # installable package
graphit knowledge export --format markdown --output ./wiki-md
graphit knowledge export --format obsidian --output ./vault
graphit knowledge export --format okf --output ./okf
```

A package can be published to the [Hub](hub.md) so other projects can search your docs without
cloning the repository.

## In the web UI

**Knowledge** shows the wiki: search, read a page next to its source and references, and start a
question. **Knowledge contexts** lists documentation installed from the Hub. **Live search** (when
agent features are available) runs an agent across several installed code and docs contexts for
questions that span projects.

![Knowledge reader with source and references](../site/assets/code-knowledge.jpg)
