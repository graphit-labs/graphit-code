# Knowledge

The Knowledge module compiles a project's documentation into a searchable wiki stored in
`<global>/projects/<id>/knowledge/index.lance`. Source files stay the authority; the dataset is a
derived, per-version index.

Code: `crates/graphit-knowledge` (selection, parsing, publication orchestration, search, export,
lint), `crates/graphit-data/src/knowledge_*` (dataset, embeddings, references, history),
`crates/graphit-app/src/foreground_knowledge_sources.rs` (daemon producer) and
`knowledge_*` modules (CLI/MCP/Ask).

## Source selection

`settings.rs`, `ignore_policy.rs`, `desired_corpus.rs`:

| Setting | Default |
|---|---|
| `knowledge.docs_dir` | `docs` |
| `knowledge.include_readme` | `true` — the root `README.*` (first eligible) is included |
| `knowledge.extensions` | md, markdown, mdx, txt, adoc, rst, puml, plantuml, yaml, yml, json, proto, graphql, gql, wsdl, xml |

Exclusions: `.wikiignore` + `.gitignore`, plus built-in protections (binary/media/archive globs,
the `.graphit/` directory and agent host directories such as `.claude/`, `.codex/`, `.agents/`).

## Compilation

Each file is compiled independently (`document.rs`):

- Markdown via `pulldown-cmark` 0.13, YAML front matter via `serde-saphyr`, with byte/event/depth
  limits.
- Front matter keys read: `title` (fallback: first H1, then file stem), `description`, `type`
  (stored as `kind`), `id` (explicit slug), `previous` / `next` (guide navigation), `references`
  (typed links to records).
- Default slug: a ULID derived from SHA-256 of the source path, so renaming content keeps the
  slug and renaming the file changes it unless `id` is set.
- `summary`: an editorial prefix of the body (UTF-8 safe truncation).
- Links: Markdown and `[[wiki]]` links to relative `*.md` paths resolve to slugs
  (`resolved_wiki_targets`); missing targets stay as dangling slugs so lint can report them;
  external URLs are ignored.
- Authored `references`: `{target_type: task|session|memory|knowledge, id, scope?, scope_id?,
  context?, relation, field?}` (`graphit-records/src/reference_projection.rs`). There is no
  reference type that targets code symbols.
- `compilation_fingerprint.rs` hashes the compiled result together with the recipe and parser
  versions; `physical_digest` hashes the source bytes. Unchanged fingerprints skip republishing.

## Dataset

One row per document, on the version's Lance branch:

| Column | Notes |
|---|---|
| `slug`, `title`, `body`, `kind`, `summary`, `description`, `summary_truncated` | compiled content |
| `source_path`, `physical_digest`, `compilation_digest`, `recipe`, `recipe_parameters` | provenance |
| `updated_at`, `stale_since`, `stale_after` | staleness |
| `resolved_wiki_targets` | outbound document links |
| `document_state` | 1 = Active, 2 = Removed |
| `reference_projection` | authored references (struct) |
| `input_fingerprint`, `vector_id`, `projection_recipe`, `role`, `vector` | added when an embedding model is first admitted |

Publication is per file and progressive (`desired_reconciliation.rs`, `source_stream.rs`,
`authored_first_publication.rs`, `document_republication.rs`): changed paths are published
through compare-and-swap commits; a partial failure returns the paths still pending. Sync history
is read from Lance transaction metadata (`knowledge_sync_history.rs`), not a separate log.

### Embeddings

One vector per document — no chunking (`embedding_projection.rs`). Input: compact JSON
`{"recipe":"knowledge-document-json-v1", title, kind, description, summary}` + newline + body.
Role `Document`. The fingerprint covers recipe, role, vector id, dimensions and text, so vectors
are reused when nothing changed. Index: IVF_FLAT, 1 partition, cosine.

## Retrieval

`search.rs`, `graphit-data/src/knowledge_search.rs`:

- `fts` — Lance full-text over `title` + `body`, filtered to active documents.
- `semantic` — nearest neighbours (`cosine | l2 | dot`).
- `hybrid` — reciprocal rank fusion, k = 60. Hits carry lexical score, semantic distance and RRF score.
- Optional rerank of the selected page when `search.rerank = true` (default off,
  `graphit-app/src/search_rerank.rs`).

Other read paths: `graphit_knowledge_id` (read a page), `_list`, `_references` (inbound/outbound
graph, `references.rs`), `_lint`, guide navigation (`navigation.rs`, authored `previous`/`next`).
Installed contexts (`imported_knowledge.rs`) serve the same operations from a Hub-installed
`index.lance`, read in place.

## Lint and staleness

- `published_lint.rs`: missing `kind`; missing `title`/`description`; orphans; broken links;
  short pages (≤ 10 words); stale pages.
- `staleness.rs`: reasons `SourceChanged`, `SourceRemoved`, `Age` (`updated_at + max_age`),
  `Dependency` (propagated transitively over inbound links).

## Export

`markdown_export.rs`, `okf_export.rs`, `graphit-app/src/knowledge_export.rs`. Formats:

- `native` (default) — a [native package](hub.md#native-packages) with `index.lance`.
- `markdown` / `obsidian` — `index.md` + `pages/<slug>.md` with generated navigation, inbound
  links and communities; Obsidian rewrites wiki links to exported files.
- `okf` — Markdown with OKF 0.2 front matter (`okf_version`, `type`, `id`, `title`,
  `generated`, `sources`, and a `graphit` extension block).

Communities (`document_communities.rs`) are Louvain clusters over the link graph, computed at
export time only (not stored).

## Ask and Live

- `graphit_knowledge_ask` answers a question from selected pages (`selected_slugs`) or from a
  retrieval (`mode`, `top_k`). The prompt is JSON `{instruction, question, pages[]}` with the
  instruction from `templates/agent-instructions/knowledge-question.md` (answer only from the
  pages, cite `[[slug]]`). It runs through one of the agent CLI providers (see [AI](ai.md)).
- `graphit_knowledge_conversation` keeps multi-turn conversations as USER-private bindings
  (provider, model, project/version, source digests).
- Live investigations (`knowledge_live/`, `live_agent_*`) run an agent CLI against selected
  installed contexts with a restricted Live MCP catalogue, streaming activity to the UI.
