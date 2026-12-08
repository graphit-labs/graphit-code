import { http, HttpResponse } from 'msw'
import type { SearchKind } from '@/api/schemas'
import { mockScenario } from './control'
import { answerRecords } from './answers'
import { docRecords } from './docs'
import { entities } from './fixtures/ast'
import { at, PROJECT } from './fixtures/ids'
import { projects } from './fixtures/projects'
import { sessions, tasks } from './fixtures/tasks'
import { memoryRecords } from './memory'
import { data, fail } from './util'

/*
 * Unified search (unified_search.rs, POST /api/search): one ranked list over every kind, each
 * source reported with its status, an optional date filter and a timeline bucketed by UTC day,
 * ISO week or month. Code has no date.
 */
type Found = { kind: SearchKind; scope: 'project' | 'user'; id: string; title: string; snippet?: string; updated?: number; created?: number }
type Leg = { kind: SearchKind; scope: 'project' | 'user' }
const LEGS: Leg[] = [
  { kind: 'task', scope: 'project' },
  { kind: 'session', scope: 'project' },
  { kind: 'memory', scope: 'project' },
  { kind: 'memory', scope: 'user' },
  { kind: 'answer', scope: 'project' },
  { kind: 'answer', scope: 'user' },
  { kind: 'knowledge', scope: 'project' },
  { kind: 'ast', scope: 'project' },
]
const DAY = 86_400_000

function records(leg: Leg, project: string): Found[] {
  const { kind, scope } = leg
  switch (kind) {
    case 'task':
      return tasks.filter((t) => t.project === project).map((t) => ({ kind, scope, id: t.id, title: t.title, snippet: t.progress?.summary ?? t.status, updated: t.updated_at, created: t.created_at }))
    case 'session':
      return sessions.filter((s) => s.project === project).map((s) => ({ kind, scope, id: s.id, title: s.title, snippet: s.progress?.summary ?? s.status, updated: s.updated_at, created: s.created_at }))
    case 'memory':
      return memoryRecords(scope === 'user' ? 'user' : project).map((m) => ({ kind, scope, id: m.id, title: m.title, snippet: m.body, updated: m.updated_at, created: m.created_at }))
    case 'answer':
      return answerRecords(scope, project).map((a) => ({ kind, scope, id: a.id, title: a.title, snippet: a.document.slice(0, 240), updated: a.updated_at, created: a.created_at }))
    case 'knowledge':
      return docRecords(project).map((d) => ({ kind, scope, id: d.slug, title: d.title, snippet: d.body.replace(/^---[\s\S]*?---/, '').slice(0, 240), updated: at(d.minutes) }))
    case 'ast':
      return project === PROJECT.code ? entities.map((e) => ({ kind, scope, id: e.entity_key, title: e.name, snippet: `${e.kind} ${e.path}:${e.start_line ?? 1}` })) : []
  }
}

/** Server-side spans: an RFC 3339 time, a date (the end of day for `until`) or `7d` / `2w` back. */
function instant(text: string | undefined, end: boolean): number | undefined {
  if (!text) return undefined
  const span = /^(\d+)([dw])$/.exec(text)
  if (span) return Date.now() - Number(span[1]) * (span[2] === 'w' ? 7 : 1) * DAY
  if (/^\d{4}-\d{2}-\d{2}$/.test(text)) return Date.parse(`${text}T00:00:00Z`) + (end ? DAY - 1 : 0)
  const parsed = Date.parse(text)
  return Number.isNaN(parsed) ? Number.NaN : parsed
}

const iso = (ms: number) => new Date(ms).toISOString().slice(0, 10)

function bucket(period: 'day' | 'week' | 'month', ms: number): { key: string; start: string; end: string } {
  const date = new Date(ms)
  if (period === 'day') return { key: iso(ms), start: iso(ms), end: iso(ms) }
  if (period === 'month') {
    const first = Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), 1)
    const last = Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0)
    return { key: iso(first).slice(0, 7), start: iso(first), end: iso(last) }
  }
  // ISO week: Monday to Sunday; the week belongs to the year of its Thursday.
  const day = (date.getUTCDay() + 6) % 7
  const monday = Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate() - day)
  const thursday = new Date(monday + 3 * DAY)
  const year = thursday.getUTCFullYear()
  const week = Math.floor((thursday.getTime() - Date.UTC(year, 0, 1)) / (7 * DAY)) + 1
  return { key: `${year}-W${String(week).padStart(2, '0')}`, start: iso(monday), end: iso(monday + 6 * DAY) }
}

type Input = { text?: string; mode?: string; kinds?: SearchKind[]; scope?: string; since?: string; until?: string; sort?: string; period?: 'day' | 'week' | 'month'; limit?: number; project?: string }

export const searchHandlers = [
  http.post(
    '/api/search',
    data((body) => {
      const input = body as unknown as Input
      const text = (input.text ?? '').trim()
      if (!text) return fail(400, 'text_required', 'text required')
      const since = instant(input.since, false)
      const until = instant(input.until, true)
      if (Number.isNaN(since)) return fail(400, 'invalid_since', 'invalid since')
      if (Number.isNaN(until)) return fail(400, 'invalid_until', 'invalid until')
      if (since !== undefined && until !== undefined && since > until) return fail(400, 'since_after_until', 'since after until')
      const project = projects.find((p) => p.dir === input.project || p.id === input.project)?.id ?? PROJECT.code
      const scope = input.scope ?? 'all'
      const mode = input.mode ?? 'hybrid'
      const words = text.toLowerCase().split(/\s+/).filter(Boolean)
      const legs = LEGS.filter((leg) => (!input.kinds?.length || input.kinds.includes(leg.kind)) && (scope === 'all' || leg.scope === scope))
      const noModel = mockScenario() === 'no_model' && mode !== 'fts'
      const found: Found[] = []
      const reports = legs.map((leg) => {
        const matches = records(leg, project).filter((item) => words.some((word) => `${item.title} ${item.snippet ?? ''}`.toLowerCase().includes(word)))
        found.push(...matches)
        const status = noModel && leg.kind !== 'task' && leg.kind !== 'session' ? { status: 'degraded', reason: 'model_unavailable' } : { status: 'ok' }
        return { ...status, kind: leg.kind, scope: leg.scope, count: matches.length }
      })
      const dated = since !== undefined || until !== undefined
      const kept = found.filter((hit) => !dated || (hit.updated !== undefined && (since === undefined || hit.updated >= since) && (until === undefined || hit.updated <= until)))
      const score = (hit: Found) => words.filter((word) => hit.title.toLowerCase().includes(word)).length * 2 + (hit.updated ? 1 : 0)
      const sorted = [...kept].sort((a, b) => score(b) - score(a) || (b.updated ?? 0) - (a.updated ?? 0))
      const sort = input.sort ?? 'relevance'
      const limited = sorted.slice(0, input.limit ?? 20)
      if (sort === 'recent') limited.sort((a, b) => (b.updated ?? 0) - (a.updated ?? 0))
      if (sort === 'timeline') limited.sort((a, b) => (a.updated ?? Infinity) - (b.updated ?? Infinity))
      const hits = limited.map((hit, i) => ({
        kind: hit.kind,
        id: hit.id,
        scope: hit.scope,
        title: hit.title,
        ...(hit.snippet ? { snippet: hit.snippet.split(/\s+/).join(' ') } : {}),
        score: 1 / (61 + i),
        created_at: hit.created ? new Date(hit.created).toISOString() : null,
        updated_at: hit.updated ? new Date(hit.updated).toISOString() : null,
        ...(hit.scope === 'project' ? { version: 'simplify' } : {}),
      }))
      const result: Record<string, unknown> = { mode, sort, total: kept.length }
      if (sort === 'timeline') {
        const times = limited.flatMap((hit) => (hit.updated ? [hit.updated] : []))
        const span = times.length ? Math.max(...times) - Math.min(...times) : 0
        const period = input.period ?? (span <= 31 * DAY ? 'day' : span <= 183 * DAY ? 'week' : 'month')
        const buckets: Array<{ key: string; start: string; end: string; count: number; kinds: Record<string, number>; ids: string[] }> = []
        const undated = { count: 0, kinds: {} as Record<string, number>, ids: [] as string[] }
        for (const hit of limited) {
          const target = hit.updated === undefined ? undated : (() => {
            const b = bucket(period, hit.updated!)
            if (buckets.at(-1)?.key !== b.key) buckets.push({ ...b, count: 0, kinds: {}, ids: [] })
            return buckets.at(-1)!
          })()
          target.count += 1
          target.kinds[hit.kind] = (target.kinds[hit.kind] ?? 0) + 1
          target.ids.push(`${hit.kind}:${hit.id}`)
        }
        result.timeline = { period, buckets, ...(undated.count ? { undated } : {}) }
      }
      return HttpResponse.json({ ...result, hits, legs: reports })
    }),
  ),
]
