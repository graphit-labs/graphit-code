import { http, HttpResponse } from 'msw'
import { PROJECT } from './fixtures/ids'
import { data, empty, fail, type Body } from './util'

/*
 * Broker-mode Hub in the shapes of crates/graphit-app/src/browser_auth/hub_*.rs: installed
 * libraries and FILE artifacts, the remote catalogue, file content, publication, unpublication,
 * authored resources, and code and docs read in place (installed or straight from the provider).
 */
const display = (name: string, description: string, tags: string[] = []) => ({ name, description, tags })
const PLATFORM = '01JH0P1A2B3C4D5E6F7G8H9JKM'
const PAYMENTS = '01JH0P1A2B3C4D5E6F7G8H9JKN'
/** The chosen project (graphit-code) publishes too, so its artifacts can be unpublished. */
const SELF = PROJECT.code

type Artifact = { artifact_type: string; id: string; name: string; description: string | null; tags: string[]; author: string | null; latest: string | null; versions: string[] }

const seedCatalog = (): Record<string, Artifact[]> => ({
  [PLATFORM]: [
    { artifact_type: 'command', id: 'review', name: 'Review', description: 'Review the current diff', tags: ['git'], author: 'platform-team', latest: '1.0.0', versions: ['1.0.0', '0.9.0'] },
    { artifact_type: 'ast', id: 'tokio', name: 'tokio', description: 'Code graph of the tokio runtime', tags: ['rust'], author: null, latest: '1.48.0', versions: ['1.48.0'] },
    // An MCP server artifact (a folder with server.py) and a config-only one (mcp.json).
    { artifact_type: 'mcp', id: 'tickets', name: 'Tickets server', description: 'Open and close tickets from the agent', tags: ['python'], author: 'platform-team', latest: '1.0.0', versions: ['1.0.0'] },
    { artifact_type: 'mcp', id: 'github-config', name: 'GitHub config', description: 'The GitHub MCP entry', tags: [], author: 'platform-team', latest: '2', versions: ['2'] },
  ],
  [PAYMENTS]: [
    { artifact_type: 'skill', id: 'release-checklist', name: 'Release checklist', description: 'Steps to cut a **release**', tags: ['release'], author: 'payments', latest: '1.2.0', versions: ['1.2.0', '1.1.0'] },
    { artifact_type: 'knowledge', id: 'payments-handbook', name: 'Payments handbook', description: 'How payments are retried and refunded', tags: ['payments'], author: 'payments', latest: '3', versions: ['3', '2'] },
    { artifact_type: 'ast', id: 'payments-code', name: 'Payments code', description: 'Code graph of the payments service', tags: ['go'], author: 'payments', latest: '2026.11.1', versions: ['2026.11.1'] },
  ],
  [SELF]: [
    { artifact_type: 'rule', id: 'commit-style', name: 'Commit style', description: 'How commit messages read', tags: [], author: 'ana.souza', latest: '2', versions: ['2', '1'] },
    ...indexedBranches(),
  ],
})

/**
 * Branches the Broker indexes from this project's repository: one artifact per branch and kind,
 * snapshots named after the commit (oldest first, as published), `latest` the newest. A branch
 * name the Hub refuses as an id is encoded; its real name is in the `branch:` tag. On
 * feature/login the docs are already at the new snapshot and the code index is still updating.
 */
function indexedBranches(): Artifact[] {
  const MAIN = 'a41d27e9c3b8f05e6d7c1b2a39480716e5d4c3b2'
  const LOGIN_DOCS = 'e07b5d3a9f1146c2b8d0a5e7f3c19b2d4a6e8f01'
  const LOGIN_CODE = '5c9e1f0d2a73b4c5d6e7f8091a2b3c4d5e6f7a8b'
  const branch = (kind: 'ast' | 'knowledge', id: string, name: string, commit: string, versions: string[]): Artifact => ({
    artifact_type: kind,
    id,
    name: `graphit-code ${name}`,
    description: `${kind === 'ast' ? 'Code index' : 'Docs'} of graphit-code at ${name}@${commit.slice(0, 12)}`,
    tags: ['auto-indexed', `branch:${name}`, `commit:${commit}`],
    author: 'graphit-indexer',
    latest: versions.at(-1) ?? null,
    versions,
  })
  const main = ['3f2a9c1b7d40', '8c1e0a6b5f92', '8c1e0a6b5f92-2', MAIN.slice(0, 12)]
  return [
    branch('ast', 'branch/main', 'main', MAIN, main),
    branch('knowledge', 'branch/main', 'main', MAIN, main),
    branch('ast', 'branch/x-mzxw6ytboi4dcmrq', 'feature/login', LOGIN_CODE, [LOGIN_CODE.slice(0, 12)]),
    branch('knowledge', 'branch/x-mzxw6ytboi4dcmrq', 'feature/login', LOGIN_DOCS, [LOGIN_CODE.slice(0, 12), LOGIN_DOCS.slice(0, 12)]),
  ]
}

const publishers = [
  { id: PLATFORM, name: 'platform-team' },
  { id: PAYMENTS, name: 'payments' },
  { id: SELF, name: 'graphit-code' },
]

const libraries = [
  { artifact_type: 'ast', id: 'tokio', version: '1.48.0', producer: PLATFORM, target: 'global_native', origin: 'HubCache', provider: 'organization-broker', alias: null, entry_name: null, display: display('tokio', 'Code graph of the tokio runtime', ['rust']) },
  { artifact_type: 'knowledge', id: 'payments-handbook', version: '3', producer: PAYMENTS, target: 'global_native', origin: 'HubCache', provider: 'organization-broker', alias: null, entry_name: null, display: display('Payments handbook', 'How payments are retried and refunded') },
  { artifact_type: 'language', id: 'cobol', version: '0.4.1', producer: PLATFORM, target: 'global_native', origin: 'Resources', provider: null, alias: null, entry_name: null, display: null },
]

type File = {
  artifact_type: string
  id: string
  version: string
  producer: string
  target: { kind: 'native_binding'; binding: string } | { kind: 'shared_adapter'; adapter: string } | { kind: 'global_cache' } | { kind: 'checkout' }
  source_origin: string
  owners?: Array<{ kind: 'direct' } | { kind: 'broker' } | { kind: 'power'; producer: string; id: string; binding: string }>
  origin: { transport: 'broker'; provider: string } | null
  alias: null
  entry_name: null
  display: { name: string; description?: string; tags: string[] } | null
}
const origin = { transport: 'broker' as const, provider: 'organization-broker' }
const seedFiles = (): File[] => [
  { artifact_type: 'skill', id: 'release-checklist', version: '1.1.0', producer: PAYMENTS, target: { kind: 'shared_adapter', adapter: 'claude' }, source_origin: 'HubCache', origin, alias: null, entry_name: null, display: display('Release checklist', 'Steps to cut a release', ['release']) },
  { artifact_type: 'command', id: 'review', version: '0.9.0', producer: PLATFORM, target: { kind: 'native_binding', binding: 'codex' }, source_origin: 'HubCache', origin, alias: null, entry_name: null, display: { name: 'Review', tags: [] }, owners: [{ kind: 'direct' }] },
  // A power and what it installed: its hook is also required by the Broker.
  { artifact_type: 'power', id: 'team/review-kit', version: '2.0.0', producer: PLATFORM, target: { kind: 'native_binding', binding: 'codex' }, source_origin: 'HubCache', origin, alias: null, entry_name: null, display: { name: 'Review kit', tags: [] }, owners: [{ kind: 'direct' }] },
  { artifact_type: 'hook', id: 'team/secrets.pre-commit.md', version: '1.0.0', producer: PLATFORM, target: { kind: 'checkout' }, source_origin: 'HubCache', origin, alias: null, entry_name: null, display: { name: 'Secrets check', tags: [] }, owners: [{ kind: 'broker' }, { kind: 'power', producer: PLATFORM, id: 'team/review-kit', binding: 'codex' }] },
]
const seedCache = (): File[] => [
  { artifact_type: 'skill', id: 'release-checklist', version: '1.1.0', producer: PAYMENTS, target: { kind: 'global_cache' }, source_origin: 'HubCache', origin, alias: null, entry_name: null, display: display('Release checklist', 'Steps to cut a release', ['release']) },
]

const authored = [
  { artifact_type: 'skill', id: 'ui-review', version: '1', name: null },
  { artifact_type: 'command', id: 'smoke', version: '0.2.0', name: null },
]
const projectHooks = [{ file: 'docs.pre-push.md', event: 'pre-push', runner: 'agent' }]
const authoredFiles: Record<string, Array<{ path: string; kind: 'File' | 'Directory'; bytes: number; content?: string }>> = {
  'ui-review': [
    { path: 'SKILL.md', kind: 'File', bytes: 64, content: '# UI review\n\nCheck both themes, both languages and 360 px.\n' },
    { path: 'examples', kind: 'Directory', bytes: 0 },
  ],
  smoke: [{ path: 'smoke.md', kind: 'File', bytes: 32, content: 'Run `make check` and report.\n' }],
}

const fileText: Record<string, string> = {
  'release-checklist/SKILL.md': '---\nname: release-checklist\n---\n# Release checklist\n\n1. Update the changelog.\n2. Tag the release.\n',
  'review/review.md': 'Review the current diff for correctness, then style.\n',
  'commit-style/commit-style.md': 'Commit subjects describe the outcome in the present tense.\n',
  'tickets/server.py': '"""Open and close tickets from the agent."""\nfrom mcp.server.mcpserver import MCPServer\n\nserver = MCPServer("tickets")\n',
  'tickets/server.py.lock': 'version = 1\n',
  'github-config/mcp.json': '{"mcpServers":{"github":{"command":"github-mcp"}}}\n',
}

// Code and docs of the contexts, read installed or straight from the provider.
const code = {
  entities: [
    { entity_key: 'k1:refund', name: 'Refund', kind: 'Function', path: 'payments/refund.go', language: 'go', start_line: 3, end_line: 6, score: 3.2 },
    { entity_key: 'k1:retry', name: 'RetryCharge', kind: 'Function', path: 'payments/retry.go', language: 'go', start_line: 1, end_line: 4, score: 2.1 },
  ],
  files: {
    'payments/refund.go': 'package payments\n\n// Refund returns a captured charge.\nfunc Refund(id string) error {\n\treturn refunds.Create(id)\n}\n',
    'payments/retry.go': 'func RetryCharge(c Charge) error {\n\t// Drafts are idempotent, so a retry never charges twice.\n\treturn charge(c)\n}\n',
  } as Record<string, string>,
}
const docs = {
  heads: [
    { slug: '1RETRIES0000000000000000AA', title: 'Retries', updated_at: null, source_path: 'docs/retries.md' },
    { slug: '1REFUNDS0000000000000000AB', title: 'Refunds', updated_at: null, source_path: 'docs/refunds.md' },
  ],
  bodies: {
    '1RETRIES0000000000000000AA': '# Retries\n\nA charge is retried on timeout. See [refunds](refunds.md).\n',
    '1REFUNDS0000000000000000AB': '# Refunds\n\nRefunds go back to the original card.\n',
  } as Record<string, string>,
}

let catalog = seedCatalog()
let files = seedFiles()
let cache = seedCache()

export function resetHub() {
  catalog = seedCatalog()
  files = seedFiles()
  cache = seedCache()
}

type Scope = { kind: 'project' | 'global_cache' }
const agent = (f: File) => (f.target.kind === 'native_binding' ? f.target.binding : f.target.kind === 'shared_adapter' ? f.target.adapter : undefined)
const listFor = (scope: Scope | undefined) => (scope?.kind === 'global_cache' ? cache : files)
const latestOf = (producer: string, id: string) => catalog[producer]?.find((a) => a.id === id)?.latest ?? null
const outcome = (operation: string, body: Body, extra: Record<string, unknown>) =>
  HttpResponse.json({ status: 'ok', operation, scope: body.scope, cache: 'Updated', publication: 'Physical(Updated)', ...extra })

/** A context is readable when it is installed, or when the request names where it is published. */
function readable(source: { id?: string; version?: string; published?: { producer?: string } } | undefined): boolean {
  if (!source?.id) return false
  if (source.published) return !!catalog[String(source.published.producer)]?.some((a) => a.id === source.id && a.versions.includes(String(source.version)))
  return libraries.some((l) => l.id === source.id && l.version === source.version)
}

export const hubHandlers = [
  http.post(
    '/api/hub/installed/native',
    data(() => HttpResponse.json({ scope: 'global_installation', entries: empty() ? [] : libraries, next_offset: null })),
  ),
  http.post(
    '/api/hub/installed/files',
    data((body) => HttpResponse.json({ status: 'ok', scope: body.scope, entries: empty() ? [] : listFor(body.scope as Scope), next_offset: null })),
  ),
  http.post(
    '/api/hub/remote/projects',
    data(() => HttpResponse.json({ status: 'ok', projects: empty() ? [] : publishers, next_cursor: null })),
  ),
  http.post(
    '/api/hub/remote/search',
    data((body) => {
      const producer = String(body.producer)
      if (!publishers.some((p) => p.id === producer)) return fail(404, 'installation_or_release_not_found')
      return HttpResponse.json({ status: 'ok', producer, artifacts: catalog[producer] ?? [], next_cursor: null })
    }),
  ),

  http.post(
    '/api/hub/files/content',
    data((body) => {
      const remote = body.remote as { selection: { producer: string; artifact_type: string; id: string; version: string }; path: string } | undefined
      const installed = body.installed as { artifact_type: string; id: string; version: string; path: string } | undefined
      const target = remote ? { ...remote.selection, path: remote.path } : installed
      if (!target) return fail(400, 'invalid_arguments')
      const text = fileText[`${target.id}/${target.path}`]
      if (text === undefined) return fail(404, 'artifact_path_not_found')
      return HttpResponse.json({
        status: 'ok',
        source: remote ? 'remote' : 'installed',
        producer: remote?.selection.producer ?? PAYMENTS,
        artifact_type: target.artifact_type,
        id: target.id,
        version: target.version,
        content: { path: target.path, content: text },
        cache: remote ? 'ephemeral' : 'Verified',
      })
    }),
  ),

  http.post(
    '/api/hub/files/install',
    data((body) => {
      const selection = body.selection as { producer: string; artifact_type: string; id: string; version: string }
      const entry = catalog[selection.producer]?.find((a) => a.id === selection.id)
      const version = selection.version === 'latest' ? entry?.latest : selection.version
      if (!entry || !version) return fail(404, 'installation_or_release_not_found')
      const scope = body.scope as Scope
      // Claude Code shares its folder with other agents, as the daemon reports it.
      const binding = String(body.binding)
      const target: File['target'] =
        scope.kind === 'global_cache' ? { kind: 'global_cache' } : binding === 'claude' ? { kind: 'shared_adapter', adapter: binding } : { kind: 'native_binding', binding }
      const list = listFor(scope).filter((f) => !(f.id === entry.id && JSON.stringify(f.target) === JSON.stringify(target)))
      list.push({ artifact_type: selection.artifact_type, id: entry.id, version, producer: selection.producer, target, source_origin: 'HubCache', origin, alias: null, entry_name: null, display: display(entry.name, entry.description ?? '') })
      if (scope.kind === 'global_cache') cache = list
      else files = list
      return outcome('install', body, { cache: 'Created', publication: 'Physical(Created)', artifact_type: selection.artifact_type, id: entry.id, version, producer: selection.producer, binding: body.binding })
    }),
  ),
  http.post(
    '/api/hub/files/update',
    data((body) => {
      const scope = body.scope as Scope
      const list = listFor(scope)
      if (body.selection === undefined) {
        const items = list
          .filter((f) => scope.kind === 'global_cache' || agent(f) === body.binding)
          .map((f) => {
            const latest = latestOf(f.producer, f.id) ?? f.version
            const item = { artifact_type: f.artifact_type, id: f.id, producer: f.producer, previous_version: f.version, target: f.target, status: 'ok', outcome: { status: 'ok', cache: latest === f.version ? 'Unchanged' : 'Updated', publication: 'Physical(Updated)', version: latest } }
            f.version = latest
            return item
          })
        return HttpResponse.json({ status: 'ok', operation: 'update_all', scope: body.scope, global: scope.kind === 'global_cache', items })
      }
      const selection = body.selection as { producer: string; id: string } | undefined
      if (!selection) return fail(400, 'invalid_arguments')
      const file = list.find((f) => f.id === selection.id && f.producer === selection.producer && (!body.binding || agent(f) === body.binding))
      if (!file) return fail(404, 'installation_or_release_not_found')
      file.version = latestOf(file.producer, file.id) ?? file.version
      return outcome('update', body, { artifact_type: file.artifact_type, id: file.id, version: file.version, producer: file.producer, binding: body.binding })
    }),
  ),
  ...(['remove', 'forget'] as const).map((operation) =>
    http.post(
      `/api/hub/files/${operation}`,
      data((body) => {
        const scope = body.scope as Scope
        const keep = listFor(scope).filter((f) => !(f.id === body.id && f.artifact_type === body.artifact_type))
        if (scope.kind === 'global_cache') cache = keep
        else files = keep
        return outcome(operation, body, {
          artifact_type: body.artifact_type,
          id: body.id,
          version: body.version,
          binding: body.binding,
          cache: 'not_attempted',
          publication: operation === 'forget' ? 'Forgotten' : 'Physical(Removed)',
        })
      }),
    ),
  ),

  http.post(
    '/api/hub/files/publish',
    data((body) => {
      const p = body.publication as { artifact_type: string; id: string; version: string; name: string; description?: string; tags?: string[]; set_latest?: boolean }
      const handWrittenHook = p.artifact_type === 'hook' && projectHooks.some((h) => p.id.split('/').pop() === h.file)
      if (!handWrittenHook && !authored.some((a) => a.id === p.id && a.artifact_type === p.artifact_type)) return fail(400, 'file_publication_failed')
      publishInto(String(body.project_id), p)
      return HttpResponse.json({
        status: 'published',
        publication: { producer: body.project_id, artifact_type: p.artifact_type, id: p.id, version: p.version, archive_sha256: 'a'.repeat(64), payload: 'published', catalog: 'published' },
        project_metadata: 'published',
      })
    }),
  ),
  http.post('/api/hub/upload', async ({ request }) => {
    const form = await request.formData()
    const metadata = JSON.parse(String(form.get('metadata'))) as { project_id: string; publication: { artifact_type: string; id: string; version: string; name: string; description?: string; tags?: string[]; set_latest?: boolean } }
    const file = form.get('file')
    // A file part, not a text field (File comes from another realm in tests, so no instanceof).
    if (!file || typeof file === 'string') return fail(400, 'invalid_arguments')
    publishInto(metadata.project_id, metadata.publication)
    const p = metadata.publication
    return HttpResponse.json({
      status: 'published',
      publication: { producer: metadata.project_id, artifact_type: p.artifact_type, id: p.id, version: p.version, archive_sha256: 'b'.repeat(64), payload: 'published', catalog: 'published' },
      project_metadata: 'unchanged',
    })
  }),
  http.post(
    '/api/hub/unpublish',
    data((body) => {
      const producer = String(body.producer)
      const target = body.target as { kind: 'version'; version: string } | { kind: 'artifact' } | { kind: 'latest'; version: string }
      const entry = catalog[producer]?.find((a) => a.id === body.id && a.artifact_type === body.artifact_type)
      if (!entry) return fail(404, 'installation_or_release_not_found')
      // Set latest: only moves the pointer to an existing version.
      if (target.kind === 'latest') {
        if (!entry.versions.includes(target.version)) return fail(404, 'installation_or_release_not_found')
        entry.latest = target.version
        return HttpResponse.json({
          status: 'latest_set',
          retraction: { producer, artifact_type: body.artifact_type, id: body.id, targeted_versions: [], desired_latest: target.version, catalog: 'updated' },
        })
      }
      const targeted = target.kind === 'artifact' ? entry.versions : [target.version]
      entry.versions = entry.versions.filter((v) => !targeted.includes(v))
      if (entry.latest && targeted.includes(entry.latest)) entry.latest = null
      const removed = entry.versions.length === 0
      if (removed) catalog[producer] = catalog[producer]!.filter((a) => a !== entry)
      return HttpResponse.json({
        status: 'unpublished',
        retraction: { producer, artifact_type: body.artifact_type, id: body.id, targeted_versions: targeted, desired_latest: removed ? null : entry.latest, catalog: removed ? 'removed' : 'updated' },
      })
    }),
  ),

  http.post(
    '/api/hub/authored/list',
    data((body) => HttpResponse.json({ status: 'ok', project_id: body.project_id, project_version: body.project_version, entries: empty() ? [] : authored, project_hooks: empty() ? [] : projectHooks, next_cursor: null })),
  ),
  http.post(
    '/api/hub/authored/review',
    data((body) =>
      HttpResponse.json({
        status: 'ok',
        project_id: body.project_id,
        project_version: body.project_version,
        artifact_type: body.artifact_type,
        id: body.id,
        version: body.version,
        source: 'Resources',
        metadata: null,
        entries: (authoredFiles[String(body.id)] ?? []).map(({ path, kind, bytes }) => ({ path, kind, bytes })),
        next_offset: null,
      }),
    ),
  ),
  http.post(
    '/api/hub/authored/content',
    data((body) => {
      const file = authoredFiles[String(body.id)]?.find((f) => f.path === body.path && f.content !== undefined)
      if (!file) return fail(404, 'artifact_path_not_found')
      return HttpResponse.json({ status: 'ok', project_id: body.project_id, project_version: body.project_version, artifact_type: body.artifact_type, id: body.id, version: body.version, content: { path: file.path, content: file.content, bytes: file.bytes } })
    }),
  ),
  http.post(
    '/api/hub/authored/install',
    data((body) => {
      const source = body.source as { project_id: string; artifact_type: string; id: string; version: string }
      files.push({ artifact_type: source.artifact_type, id: source.id, version: source.version, producer: source.project_id, target: { kind: 'native_binding', binding: String(body.binding) }, source_origin: 'Resources', origin: null, alias: null, entry_name: null, display: null })
      return HttpResponse.json({ status: 'ok', operation: 'install_local', scope: body.scope, source: 'local', cache: 'not_attempted', publication: 'Physical(Created)', artifact_type: source.artifact_type, id: source.id, version: source.version, producer: source.project_id, binding: body.binding })
    }),
  ),

  // Code and docs of a context, installed or (with `published`) straight from the provider.
  http.post(
    '/api/ast/imported/search',
    data((body) => {
      const source = body.source as { id: string; version: string; published?: { producer: string } }
      if (!readable(source)) return fail(409, 'remote_native_read_failed')
      const query = String((body.search as { query: string }).query).toLowerCase()
      return HttpResponse.json({ status: 'available', mode: 'fts', results: code.entities.filter((e) => e.name.toLowerCase().includes(query) || e.path.includes(query)) })
    }),
  ),
  http.post(
    '/api/ast/imported/source',
    data((body) => {
      if (!readable(body.source as { id: string })) return fail(409, 'remote_native_read_failed')
      const path = String((body.input as { path: string }).path)
      const text = code.files[path]
      if (text === undefined) return fail(404, 'source_not_found')
      return HttpResponse.json({ origin: 'indexed', selection: { source: text, total_lines: text.split('\n').length } })
    }),
  ),
  http.post(
    '/api/knowledge/imported/heads',
    data((body) => {
      const input = body.input as { source: { artifact: { id: string; version: string } }; published?: { producer: string } }
      if (!readable({ ...input.source.artifact, published: input.published })) return fail(409, 'remote_native_read_failed')
      return HttpResponse.json({ source: input.source, native: { state: 'published', heads: docs.heads } })
    }),
  ),
  http.post(
    '/api/knowledge/imported/search',
    data((body) => {
      const input = body.input as { source: unknown; search: { query: string } }
      const query = input.search.query.toLowerCase()
      const hits = docs.heads
        .filter((h) => (docs.bodies[h.slug] ?? '').toLowerCase().includes(query))
        .map((h) => ({ slug: h.slug, title: h.title, preview: { text: (docs.bodies[h.slug] ?? '').split('\n')[2] ?? '', truncated: false } }))
      return HttpResponse.json({ source: input.source, focused_source: null, native: { state: hits.length ? 'hits' : 'no_hits', total: hits.length, hits, next_cursor: null } })
    }),
  ),
  http.post(
    '/api/knowledge/imported/page',
    data((body) => {
      const input = body.input as { source: unknown; slug: string }
      const head = docs.heads.find((h) => h.slug === input.slug)
      const page = head
        ? { state: 'found', document: { slug: head.slug, title: head.title, body: docs.bodies[head.slug], source_path: head.source_path, previous: null, next: null } }
        : { state: 'page_absent' }
      return HttpResponse.json({ source: input.source, focused_source: null, native: { state: 'published', page } })
    }),
  ),
]

function publishInto(producer: string, p: { artifact_type: string; id: string; version: string; name: string; description?: string; tags?: string[]; set_latest?: boolean }) {
  if (!publishers.some((x) => x.id === producer)) publishers.push({ id: producer, name: 'graphit-code' })
  const list = (catalog[producer] ??= [])
  const entry = list.find((a) => a.id === p.id && a.artifact_type === p.artifact_type)
  if (entry) {
    entry.versions = [p.version, ...entry.versions.filter((v) => v !== p.version)]
    if (p.set_latest || !entry.latest) entry.latest = p.version
  } else {
    list.push({ artifact_type: p.artifact_type, id: p.id, name: p.name, description: p.description ?? null, tags: p.tags ?? [], author: 'ana.souza', latest: p.version, versions: [p.version] })
  }
}
