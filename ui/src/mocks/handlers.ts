import { http, HttpResponse } from 'msw'
import type { Entity, SessionRecord, TaskRecord, TaskStatus } from '@/api/schemas'
import { mockMode, mockScenario } from './control'
import { calls, entities, files } from './fixtures/ast'
import { knowledge, memories } from './fixtures/context'
import { ACTOR, ACTORS, PROJECT, ns } from './fixtures/ids'
import { data, empty, fail, latency, projectOf, withActors } from './util'
import { projectSelection, projects } from './fixtures/projects'
import { sessions as seedSessions, tasks as seedTasks } from './fixtures/tasks'
import { aiKeyHandlers, resetAiKeys } from './aiKeys'
import { answerHandlers, resetAnswers } from './answers'
import { docsHandlers } from './docs'
import { hubHandlers, resetHub } from './hub'
import { liveHandlers, mockAgent, resetLive } from './live'
import { memoryHandlers, resetMemories } from './memory'
import { meshHandlers, resetMesh } from './mesh'
import { presenceHandlers, resetPresence } from './presence'
import { searchHandlers } from './search'
import { statusHandlers } from './status'

/*
 * Mock daemon for development and tests. Paths, bodies and response shapes follow the real
 * UI API (crates/graphit-app/src/source_server/local_ui.rs and the modules it routes to).
 */

// Mutable copies so the write endpoints change what later reads return.
const db = {
  sessions: structuredClone(seedSessions),
  tasks: structuredClone(seedTasks),
}

export function resetMockDb() {
  db.sessions = structuredClone(seedSessions)
  db.tasks = structuredClone(seedTasks)
  resetMemories()
  resetAnswers()
  resetHub()
  resetLive()
  resetPresence()
  resetMesh()
  resetAiKeys()
}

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
    // The latest progress note of a session in progress, as the server reads it with the heads.
    ...(s.status === 'in_progress' && s.progress ? { progress_summary: s.progress.summary, ...(s.progress.next_step ? { next_step: s.progress.next_step } : {}) } : {}),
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
const byName = (name: string) => entities.find((e) => e.name === name)!
const byKey = (key: string) => entities.find((e) => e.entity_key === key)

function symbolEntity(e: Entity, distance?: number) {
  return {
    kind: e.kind,
    entity_key: e.entity_key,
    name: e.name,
    path: e.path,
    start_line: e.start_line,
    end_line: e.end_line,
    language: e.language ?? null,
    ...(distance === undefined ? {} : { distance }),
  }
}

function callersOf(name: string) {
  return calls.filter(([, callee]) => callee === name).map(([caller]) => caller)
}

function calleesOf(name: string) {
  return calls.filter(([caller]) => caller === name).map(([, callee]) => callee)
}

/** Breadth-first reach over the CALLS fixture, nearest first. */
function reach(name: string, step: (name: string) => string[], depth: number) {
  const seen = new Map<string, number>([[name, 0]])
  let frontier = [name]
  for (let hop = 1; hop <= depth; hop++) {
    frontier = frontier.flatMap(step).filter((next) => !seen.has(next))
    frontier.forEach((next) => seen.set(next, hop))
  }
  seen.delete(name)
  return [...seen].map(([next, hop]) => symbolEntity(byName(next), hop))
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
  // Which deployment the UI talks to and which features exist (local_ui/api.rs).
  http.get('/api/capabilities', async () => {
    await latency()
    const broker = mockMode() === 'broker'
    const agent = mockAgent()
    return HttpResponse.json({
      mode: broker ? 'broker' : 'local',
      features: {
        hub: broker,
        live: agent.available,
        dream: !broker,
        status: !broker,
        task_write: !broker,
        memory_write: true,
        semantic_search: mockScenario() !== 'no_model',
        answers: true,
        answer_refine: agent.available,
      },
      agent,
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
    const items = mockScenario() === 'no_projects' ? [] : projects.filter((p) => !query || p.name.toLowerCase().includes(query))
    return HttpResponse.json({ items })
  }),

  http.get('/api/daemon/status', async () => {
    await latency()
    return HttpResponse.json({ pid: 41233, state: 'running' })
  }),

  ...['/api/tasks/contexts'].map((path) =>
    http.post(
      path,
      data(() => {
        if (mockScenario() === 'no_projects') return HttpResponse.json({ contexts: [], current: null, projects: [] })
        return HttpResponse.json({
          current: projectSelection(PROJECT.code),
          contexts: projects.filter((p) => p.dir).map((p) => projectSelection(p.id)),
          projects: projects.map((p) => ({ project_id: p.id, name: p.name })),
        })
      }),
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
              return {
                id: s.id,
                title: s.title,
                owner: s.owner!,
                updated_at: `${s.updated_at}000000`,
                completed_tasks: head.completed_tasks,
                total_tasks: head.total_tasks,
                ...(s.progress ? { progress_summary: s.progress.summary, next_step: s.progress.next_step ?? null } : {}),
              }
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
        actors: ACTORS,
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
      return HttpResponse.json(withActors({ items: items.sort((a, b) => b.updated_at - a.updated_at) }))
    }),
  ),

  ...['/api/tasks/catalogue'].map((path) =>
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
          return HttpResponse.json(withActors({ items }))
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
        return HttpResponse.json(withActors({ items }))
      }),
    ),
  ),

  ...['/api/tasks/get'].map((path) =>
    http.post(
      path,
      data((body) => {
        const id = (body.input as { id?: string } | undefined)?.id
        const session = db.sessions.find((s) => s.id === id)
        if (session) return HttpResponse.json(withActors(sessionRecord(session)))
        const t = db.tasks.find((item) => item.id === id)
        if (!t) return fail(404, 'task_not_found', 'task not found')
        const { project: _p, ...record } = t
        return HttpResponse.json(withActors({ ...record, ready: isReady(t), history: record.history?.slice(-50) }))
      }),
    ),
  ),

  // Same input as graphit_task_save (status, flagged, …) for an existing record.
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

  // Same input as graphit_task_note: {id, body, kind?, next_step?}.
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
    '/api/ast/symbol',
    data((body) => {
      const entity = byKey(String(body.entity_key ?? ''))
      return entity ? HttpResponse.json({ entity: symbolEntity(entity) }) : fail(404, 'symbol_not_found')
    }),
  ),

  http.post(
    '/api/ast/impact',
    data((body) => {
      const input = body as { entity_key?: string; direction?: 'incoming' | 'outgoing'; depth?: number }
      const entity = byKey(input.entity_key ?? '')
      if (!entity) return HttpResponse.json({ status: 'available', items: [] })
      const step = input.direction === 'outgoing' ? calleesOf : callersOf
      return HttpResponse.json({ status: 'available', items: reach(entity.name, step, input.depth ?? 2) })
    }),
  ),

  http.post(
    '/api/ast/query',
    data((body) => {
      const q = (body.query ?? {}) as { query?: string }
      const text = (q.query ?? '').trim()
      if (!/^(MATCH|OPTIONAL|CALL|RETURN|WITH|UNWIND)\b/i.test(text)) {
        return new HttpResponse(`Parser exception: extraneous input '${text.split(/\s+/)[0] ?? ''}' at line 1.`, { status: 400 })
      }
      const fns = entities.filter((e) => e.kind === 'Function')
      return HttpResponse.json({
        columns: ['f.name', 'callers'],
        rows: fns.map((e) => [
          { type: 'STRING', value: e.name },
          { type: 'INT64', value: String(callersOf(e.name).length) },
        ]),
      })
    }),
  ),

  ...memoryHandlers,
  ...aiKeyHandlers,
  ...answerHandlers,
  ...searchHandlers,
  ...docsHandlers,
  ...statusHandlers,
  ...hubHandlers,
  ...liveHandlers,
  ...presenceHandlers,
  ...meshHandlers,
]
