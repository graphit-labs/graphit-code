import { http, HttpResponse } from 'msw'
import { PROJECT, ns } from './fixtures/ids'
import { data, empty, fail, projectOf } from './util'

/*
 * Project Knowledge in the shapes of foreground_knowledge: heads, page (with its markdown body,
 * front matter included) and search hits with previews.
 */
type Doc = { slug: string; title: string; source_path: string; minutes: number; body: string }

const docs: Record<string, Doc[]> = {
  [PROJECT.code]: [
    {
      slug: '2XBCSHJT3GBPG7PPW2YH9ND17G',
      title: 'Architecture',
      source_path: 'docs/architecture/README.md',
      minutes: 120,
      body: `---
title: "Architecture"
description: "How the daemon, CLI and UI fit together."
---

# Architecture

Graphit is a local-first context service for coding agents. One per-user daemon indexes the
projects you work in and serves them to agents (MCP), to the CLI and to the [web UI](../guides/daemon-and-ui.md).

## Crates

| Crate | Role |
|---|---|
| \`graphit-app\` | CLI, HTTP listener, MCP servers, web UI |
| \`graphit-records\` | Task and Memory stores |
| \`graphit-ast\` | Code graph and search |

- [x] One daemon per user
- [ ] Remote daemons

\`\`\`rust
fn main() {
    println!("hello");
}
\`\`\`
`,
    },
    {
      slug: '3RKY7HD5DKWXX7WNGNVWM1NNQF',
      title: 'Daemon and web UI',
      source_path: 'docs/guides/daemon-and-ui.md',
      minutes: 60 * 9,
      body: `# Daemon and web UI

One daemon per user installation does the background work for all your projects.

\`\`\`bash
graphit daemon status
graphit ui
\`\`\`

See the [architecture](../architecture/README.md) for how the parts fit.
`,
    },
    {
      slug: '3XJWHQPDTPZP2TM83D7W7JGCKF',
      title: 'Troubleshooting',
      source_path: 'docs/guides/troubleshooting.md',
      minutes: 60 * 30,
      body: '# Troubleshooting\n\nRun `graphit daemon status` first. <script>alert(1)</script>\n',
    },
    { slug: '2XNEEGJGWAF66NGDH8VGNC6EH4', title: 'README', source_path: 'README.md', minutes: 60 * 24 * 3, body: '# Graphit\n\nContext for coding agents.\n' },
  ],
}

const head = (doc: Doc) => ({ slug: doc.slug, title: doc.title, updated_at: ns(doc.minutes), source_path: doc.source_path })
const of = (body: Parameters<typeof projectOf>[0]) => docs[projectOf(body)] ?? []

/** A project's pages (slug, title, minutes since the last change), for the unified search mock. */
export function docRecords(project: string): Array<{ slug: string; title: string; body: string; minutes: number }> {
  return docs[project] ?? []
}

export const docsHandlers = [
  http.post(
    '/api/knowledge/heads',
    data((body) => {
      const items = of(body)
      if (empty() || items.length === 0) return HttpResponse.json({ native: { state: 'no_corpus' } })
      return HttpResponse.json({ source: { kind: 'project_knowledge' }, native: { state: 'published', heads: items.map(head) } })
    }),
  ),
  http.post(
    '/api/knowledge/page',
    data((body) => {
      const slug = (body.input as { slug?: string } | undefined)?.slug
      const items = of(body)
      const index = items.findIndex((doc) => doc.slug === slug)
      if (index < 0) return HttpResponse.json({ native: { state: 'published', page: { state: 'page_absent' } } })
      const doc = items[index]!
      const near = (other?: Doc) => (other ? { slug: other.slug, title: other.title } : null)
      return HttpResponse.json({
        native: {
          state: 'published',
          page: {
            state: 'found',
            document: { slug: doc.slug, title: doc.title, body: doc.body, source_path: doc.source_path, resolved_wiki_targets: [], previous: near(items[index - 1]), next: near(items[index + 1]) },
          },
        },
      })
    }),
  ),
  http.post(
    '/api/knowledge/lint',
    data((body) => {
      const items = of(body)
      if (items.length === 0) return HttpResponse.json({ state: 'no_corpus' })
      const findings = items
        .filter((doc) => !doc.body.startsWith('---'))
        .map((doc) => ({
          code: 'missing_metadata',
          severity: 'recommendation',
          location: { slug: doc.slug, source_path: `knowledge-source/path/${doc.source_path}`, field: 'description', line: null, basis: 'published_metadata' },
          message: 'Set a nonempty description in the authored document metadata',
        }))
      return HttpResponse.json({ state: 'published', total_pages: items.length, issue_count: findings.length, findings })
    }),
  ),
  http.post(
    '/api/knowledge/search',
    data((body) => {
      const query = String((body.input as { query?: string } | undefined)?.query ?? '').toLowerCase()
      if (!query) return fail(400, 'invalid_arguments')
      const hits = of(body)
        .filter((doc) => `${doc.title} ${doc.body}`.toLowerCase().includes(query))
        .map((doc) => ({ slug: doc.slug, title: doc.title, preview: { text: doc.body.replace(/[#`*]/g, '').slice(0, 160), truncated: doc.body.length > 160 } }))
      return HttpResponse.json({ native: { state: hits.length ? 'hits' : 'no_hits', total: hits.length, hits } })
    }),
  ),
]
