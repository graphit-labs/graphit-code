import { delay, http, HttpResponse } from 'msw'
import type { Entity, GraphNode, SessionRecord, TaskRecord, TaskStatus } from '@/api/schemas'
import { mockMode, mockScenario } from './control'
import { calls, entities, files } from './fixtures/ast'
import { knowledge, memories } from './fixtures/context'
import { ACTOR, PROJECT, ns } from './fixtures/ids'
import { projectSelection, projects } from './fixtures/projects'
import { sessions as seedSessions, tasks as seedTasks } from './fixtures/tasks'

/*
 * Mock daemon for development and tests. Paths, bodies and response shapes follow the real
 * UI API (crates/graphit-app/src/source_server/local_ui.rs and the modules it routes to).
 * Endpoints marked PROPOSED do not exist in the daemon yet.
 */

type Body = { selection?: { project_id?: string }; input?: Record<string, unknown> } & Record<string, unknown>

// Mutable copies so the proposed write endpoints change what later reads return.
const db = {
  sessions: structuredClone(seedSessions),
  tasks: structuredClone(seedTasks),
}

export function resetMockDb() {
  db.sessions = structuredClone(seedSessions)
  db.tasks = structuredClone(seedTasks)
}

const fail = (status: number, code: string, message?: string) =>
  HttpResponse.json({ error: message ? { code, message } : { code } }, { status })

async function latency() {
  if (import.meta.env.MODE === 'test') return
  await delay(250 + Math.random() * 400)
}

function projectOf(body: Body): string {
  return body.selection?.project_id ?? PROJECT.code
}

async function read(request: Request): Promise<Body> {
  try {
    return (await request.json()) as Body
  } catch {
    return {}
  }
}

/** Wraps a data handler with latency and the dev "error" scenario. */
function data(handler: (body: Body) => Response | Promise<Response>) {
  return async ({ request }: { request: Request }) => {
    await latency()
    if (request.method === 'POST' && request.headers.get('x-graphit-request') !== 'ui') {
      return fail(403, 'local_origin_required')
    }
    if (mockScenario() === 'error') {
      return fail(503, 'selection_unavailable', 'The daemon could not open the record store for this project.')
    }
    return handler(request.method === 'POST' ? await read(request) : {})
  }
}

const empty = () => mockScenario() === 'empty'

function sessionHead(s: (typeof db.sessions)[number]) {
  const linked = db.tasks.filter((t) => t.session_id === s.id && t.status !== 'cancelled')
  return {
    id: s.id,
    title: s.title,
    status: s.status,
    ...(s.owner ? { owner: s.owner } : {}),
    completed_tasks: linked.filter((t) => t.status === 'completed').length,
    total_tasks: linked.length,
    updated_at: s.updated_at,
  }
}

function taskSummary(t: (typeof db.tasks)[number]) {
  const { project: _p, kind: _k, description: _d, acceptance: _a, commit: _c, progress: _g, references: _r, revision: _v, history: _h, comments: _m, ...summary } = t
  return summary
}

function isReady(t: TaskRecord) {
  return t.depends_on.every((id) => db.tasks.find((d) => d.id === id)?.status === 'completed')
}

function sessionRecord(s: (typeof db.sessions)[number]): SessionRecord {
  const { project: _p, ...record } = s
  return { ...record, tasks: db.tasks.filter((t) => t.session_id === s.id).map((t) => ({ ...taskSummary(t), ready: isReady(t) })) }
}

// ── AST graph helpers ───────────────────────────────────────────────────────
const nodeId = (e: Entity) => ({ table: 4, row: String(entities.indexOf(e) + 17) })
const byName = (name: string) => entities.find((e) => e.name === name)!
const byKey = (key: string) => entities.find((e) => e.entity_key === key)

function graphNode(e: Entity): GraphNode {
  return {
    id: nodeId(e),
    label: e.kind,
    primary_key: { name: 'entity_key', value: { type: 'string', value: e.entity_key } },
    properties: [
      { name: 'name', value: { type: 'string', value: e.name } },
      { name: 'path', value: { type: 'string', value: e.path } },
      { name: 'line_number', value: { type: 'int64', value: String(e.start_line ?? 0) } },
      { name: 'cluster', value: { type: 'null' } },
    ],
  }
}

function queryNode(e: Entity) {
  return {
    type: 'NODE',
    value: {
      id: { type: 'INTERNAL_ID', value: nodeId(e) },
      label: { type: 'STRING', value: e.kind },
      properties: {
        type: 'PROPERTIES',
        value: {
          entity_key: { type: 'STRING', value: e.entity_key },
          name: { type: 'STRING', value: e.name },
          path: { type: 'STRING', value: e.path },
          line_number: { type: 'INT64', value: String(e.start_line ?? 0) },
        },
      },
    },
  }
}

function callersOf(name: string) {
  return calls.filter(([, callee]) => callee === name).map(([caller]) => caller)
}

function searchScore(e: Entity, terms: string[], semantic: boolean): number {
  const name = e.name.toLowerCase()
  const path = e.path.toLowerCase()
  const body = semantic
    ? (files[e.path] ?? '')
        .split('\n')
        .slice((e.start_line ?? 1) - 1, e.end_line ?? undefined)
        .join(' ')
        .toLowerCase()
    : ''
  let score = 0
  for (const term of terms) {
    if (name === term) score += 6
    else if (name.includes(term)) score += 3
    if (path.includes(term)) score += 1
    if (semantic && term.length > 3 && body.includes(term)) score += 1
  }
  return score
}

export const handlers = [
  // PROPOSED: tells the UI which deployment it talks to and which features exist.
  http.get('/api/capabilities', async () => {
    await latency()
    const broker = mockMode() === 'broker'
    return HttpResponse.json({
      mode: broker ? 'broker' : 'local',
      features: {
        hub: broker,
        live: broker,
        ask: broker,
        dream: !broker,
        task_write: true,
        semantic_search: mockScenario() !== 'no_model',
      },
    })
  }),

  http.get('/auth/session', async () => {
    await latency()
    return HttpResponse.json(
      mockMode() === 'broker'
        ? { mode: 'broker', provider: 'organization-broker', username: 'ana.souza', subject: 'identity-6f1c', anonymous: false, expires_at: null }
        : { mode: 'local', provider: 'local', username: null, subject: null, anonymous: true, expires_at: null },
    )
  }),

  http.post('/auth/logout', () => new HttpResponse(null, { status: 204 })),

  http.get('/api/projects', async ({ request }) => {
    await latency()
    const query = new URL(request.url).searchParams.get('query')?.toLowerCase()
    const items = projects.filter((p) => !query || p.name.toLowerCase().includes(query))
    return HttpResponse.json({ items })
  }),

  http.get('/api/daemon/status', async () => {
    await latency()
    return HttpResponse.json({ pid: 41233, state: 'running' })
  }),

  ...['/api/now/web/contexts', '/api/tasks/contexts', '/api/ast/contexts'].map((path) =>
    http.post(
      path,
      data(() =>
        HttpResponse.json({
          current: projectSelection(PROJECT.code),
          contexts: projects.filter((p) => p.dir).map((p) => projectSelection(p.id)),
          projects: projects.map((p) => ({ project_id: p.id, name: p.name })),
        }),
      ),
    ),
  ),

  http.post(
    '/api/now/web/snapshot',
    data((body) => {
      const project = projectOf(body)
      const sel = body.selection as Record<string, string> | undefined
      if (!sel?.project_dir || !sel.project_id || !sel.project_version) {
        return fail(400, 'invalid_selection', 'invalid selection')
      }
      const active = <T extends { status: TaskStatus; owner?: string }>(r: T) => r.status === 'in_progress' && !!r.owner
      const byRecent = (a: { updated_at: number }, b: { updated_at: number }) => b.updated_at - a.updated_at
      const sessionItems = empty()
        ? []
        : db.sessions
            .filter((s) => s.project === project && active(s))
            .sort(byRecent)
            .map((s) => {
              const head = sessionHead(s)
              return { id: s.id, title: s.title, owner: s.owner!, updated_at: `${s.updated_at}000000`, completed_tasks: head.completed_tasks, total_tasks: head.total_tasks }
            })
      const taskItems = empty()
        ? []
        : db.tasks
            .filter((t) => t.project === project && active(t))
            .sort(byRecent)
            .map((t) => ({ id: t.id, session_id: t.session_id, title: t.title, owner: t.owner!, updated_at: `${t.updated_at}000000` }))
      const mem = empty() ? undefined : memories[project]
      const docs = empty() ? undefined : knowledge[project]
      const section = <T,>(items: T[] | undefined, corpus = true) =>
        items === undefined || !corpus
          ? { availability: 'no_corpus', items: [], total: 0, has_more: false, error: null }
          : { availability: 'available', items: items.slice(0, 20), total: items.length, has_more: items.length > 20, error: null }
      return HttpResponse.json({
        selection: sel,
        snapshot: {
          project_id: project,
          generated_at: ns(0),
          sections: {
            tasks: section(taskItems),
            sessions: section(sessionItems),
            memories: section(mem),
            knowledge:
              project === PROJECT.broker
                ? { availability: 'failed', items: [], total: null, has_more: null, error: 'unavailable' }
                : section(docs),
          },
        },
      })
    }),
  ),

  http.post(
    '/api/tasks/session-heads',
    data((body) => {
      const project = projectOf(body)
      const items = empty() ? [] : db.sessions.filter((s) => s.project === project).map(sessionHead)
      return HttpResponse.json({ items: items.sort((a, b) => b.updated_at - a.updated_at) })
    }),
  ),

  ...['/api/tasks/catalogue', '/api/tasks/search'].map((path) =>
    http.post(
      path,
      data((body) => {
        const project = projectOf(body)
        const input = (body.input ?? {}) as { kind?: string; text?: string; status?: string; flagged?: boolean; blocked?: boolean; session_id?: string; limit?: number }
        const text = input.text?.toLowerCase()
        if (empty()) return HttpResponse.json({ items: [] })
        if (input.kind === 'session') {
          const items = db.sessions
            .filter((s) => s.project === project && (!input.status || s.status === input.status) && (!text || s.title.toLowerCase().includes(text)))
            .map((s) => ({ kind: 'session', ...sessionHead(s) }))
          return HttpResponse.json({ items })
        }
        const items = db.tasks
          .filter(
            (t) =>
              t.project === project &&
              (!input.status || t.status === input.status) &&
              (input.flagged === undefined || t.flagged === input.flagged) &&
              (input.blocked === undefined || !isReady(t) === input.blocked) &&
              (!input.session_id || t.session_id === input.session_id) &&
              (!text || t.title.toLowerCase().includes(text)),
          )
          .sort((a, b) => b.updated_at - a.updated_at)
          .slice(0, input.limit ?? 20)
          .map((t) => ({ kind: 'task', ...taskSummary(t), ready: isReady(t) }))
        return HttpResponse.json({ items })
      }),
    ),
  ),

  ...['/api/tasks/get', '/api/tasks/session'].map((path) =>
    http.post(
      path,
      data((body) => {
        const id = (body.input as { id?: string } | undefined)?.id
        const session = db.sessions.find((s) => s.id === id)
        if (session) return HttpResponse.json(sessionRecord(session))
        const t = db.tasks.find((item) => item.id === id)
        if (!t) return fail(404, 'task_not_found', 'task not found')
        const { project: _p, ...record } = t
        return HttpResponse.json({ ...record, ready: isReady(t), history: record.history?.slice(-50) })
      }),
    ),
  ),

  // PROPOSED: same input as graphit_task_save (status, flagged, …) for an existing record.
  http.post(
    '/api/tasks/save',
    data((body) => {
      const input = (body.input ?? {}) as { id?: string; status?: TaskStatus; flagged?: boolean }
      const t = db.tasks.find((item) => item.id === input.id)
      if (!t) return fail(404, 'task_not_found', 'task not found')
      const changed: string[] = []
      if (input.status && input.status !== t.status) {
        t.status = input.status
        changed.push('status')
      }
      if (input.flagged !== undefined && input.flagged !== t.flagged) {
        t.flagged = input.flagged
        changed.push('flagged')
      }
      t.updated_at = Date.now()
      t.revision += 1
      if (changed.length) t.history = [...(t.history ?? []), { at: t.updated_at, actor: ACTOR.human, kind: 'updated', fields_changed: changed }]
      const session = db.sessions.find((s) => s.id === t.session_id)
      if (session) session.updated_at = t.updated_at
      return HttpResponse.json({ id: t.id, status: t.status })
    }),
  ),

  // PROPOSED: same input as graphit_task_note: {id, body, kind?, next_step?}.
  http.post(
    '/api/tasks/note',
    data((body) => {
      const input = (body.input ?? {}) as { id?: string; body?: string; kind?: string; next_step?: string }
      if (!input.body?.trim()) return fail(400, 'invalid_arguments')
      const now = Date.now()
      const session = db.sessions.find((s) => s.id === input.id)
      if (session) {
        if (input.kind && input.kind !== 'progress') return fail(400, 'invalid_arguments', 'sessions accept progress notes only')
        session.progress = { summary: input.body, ...(input.next_step ? { next_step: input.next_step } : {}), at: now }
        session.updated_at = now
        session.history = [...(session.history ?? []), { at: now, actor: ACTOR.human, kind: 'updated', fields_changed: ['progress'] }]
        return HttpResponse.json({ id: session.id })
      }
      const t = db.tasks.find((item) => item.id === input.id)
      if (!t) return fail(404, 'task_not_found', 'task not found')
      const kind = (input.kind ?? 'progress') as 'progress' | 'note' | 'decision' | 'problem' | 'lesson' | 'knowledge'
      if (kind === 'progress') {
        t.progress = { summary: input.body, ...(input.next_step ? { next_step: input.next_step } : {}), at: now }
        t.history = [...(t.history ?? []), { at: now, actor: ACTOR.human, kind: 'updated', fields_changed: ['progress'] }]
      } else {
        t.comments = [...(t.comments ?? []), { id: `01JEN${String(now).slice(-21)}`.slice(0, 26), kind, body: input.body, actor: ACTOR.human, at: now }]
        t.history = [...(t.history ?? []), { at: now, actor: ACTOR.human, kind: 'comment' }]
      }
      t.updated_at = now
      return HttpResponse.json({ id: t.id })
    }),
  ),

  http.post(
    '/api/ast/search',
    data((body) => {
      const search = (body.search ?? {}) as { query?: string; mode?: string; k?: number; rerank?: boolean }
      const mode = search.mode ?? 'semantic'
      const noModel = mockScenario() === 'no_model'
      if (empty()) return HttpResponse.json({ status: 'index_empty', results: [] })
      if (noModel && (mode === 'semantic' || mode === 'vector')) return HttpResponse.json({ status: 'model_unavailable', results: [] })
      const terms = (search.query ?? '')
        .toLowerCase()
        .split(/[^a-z0-9_]+/)
        .filter((term) => term.length > 1)
      const semantic = mode !== 'fts' && !noModel
      const results = entities
        .map((e) => ({ e, score: searchScore(e, terms, semantic) }))
        .filter((hit) => hit.score > 0)
        .sort((a, b) => b.score - a.score)
        .slice(0, search.k ?? 10)
        .map(({ e, score }, i) => ({
          ...e,
          data_key: `d-${e.name}`,
          grammar: e.language,
          ...(mode === 'fts' || noModel ? { score } : mode === 'hybrid' ? { score: score / 100, lexical_score: score, distance: 0.12 + i * 0.04 } : { distance: 0.12 + i * 0.04 }),
          ...(search.rerank ? { rerank_score: 0.95 - i * 0.07, rerank_rank: i + 1 } : {}),
        }))
      return HttpResponse.json({
        status: 'available',
        mode,
        ...(noModel && mode === 'hybrid' ? { vector_status: 'model_unavailable' } : {}),
        results,
      })
    }),
  ),

  http.post(
    '/api/ast/source',
    data((body) => {
      const source = (body.source ?? {}) as { path?: string; start_line?: number; end_line?: number }
      const text = source.path ? files[source.path] : undefined
      if (text === undefined) return fail(404, 'source_not_found', 'The file is not in the index.')
      const lines = text.replace(/\n$/, '').split('\n')
      const start = Math.max(1, source.start_line ?? 1)
      const end = Math.min(lines.length, source.end_line ?? lines.length)
      return HttpResponse.json({
        origin: 'indexed',
        selection: { source: lines.slice(start - 1, end).join('\n') + '\n', total_lines: lines.length, start_line: start, end_line: end },
      })
    }),
  ),

  http.post(
    '/api/ast/neighborhood',
    data((body) => {
      const n = (body.neighborhood ?? {}) as { anchor_key?: { value?: string } }
      const anchor = byKey(n.anchor_key?.value ?? '')
      if (!anchor) return fail(404, 'anchor_not_found', 'The symbol is not in the index.')
      const edges = calls.filter(([a, b]) => a === anchor.name || b === anchor.name)
      const others = [...new Set(edges.flat())].map(byName)
      return HttpResponse.json({
        anchor: nodeId(anchor),
        nodes: others.map(graphNode),
        edges: edges.map(([a, b], i) => ({
          id: { member: 0, row: String(300 + i) },
          from: nodeId(byName(a)),
          to: nodeId(byName(b)),
          relationship: 'CALLS',
          uid: `e-${300 + i}`,
          properties: [],
        })),
        next_cursor: null,
      })
    }),
  ),

  http.post(
    '/api/ast/query',
    data((body) => {
      const q = (body.query ?? {}) as { query?: string; parameters?: { anchor_key?: string } }
      const text = (q.query ?? '').trim()
      if (!/^(MATCH|OPTIONAL|CALL|RETURN|WITH|UNWIND)\b/i.test(text)) {
        return fail(400, 'ast_query_failed', `Parser exception: extraneous input '${text.split(/\s+/)[0] ?? ''}' at line 1.`)
      }
      if (/CALLS\*1\.\.2/.test(text)) {
        const anchor = byKey(q.parameters?.anchor_key ?? '')
        const direct = anchor ? callersOf(anchor.name) : []
        const second = direct.flatMap(callersOf)
        const impacted = [...new Set([...direct, ...second])].map(byName)
        return HttpResponse.json({ columns: ['n'], rows: impacted.map((e) => [queryNode(e)]) })
      }
      const fns = entities.filter((e) => e.kind === 'Function')
      return HttpResponse.json({
        columns: ['f', 'callers'],
        rows: fns.map((e) => [queryNode(e), { type: 'INT64', value: String(callersOf(e.name).length) }]),
      })
    }),
  ),
]
