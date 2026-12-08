import { http, HttpResponse } from 'msw'
import type { Memory } from '@/api/schemas'
import { ACTOR, PROJECT, at } from './fixtures/ids'
import { data, empty, fail, projectOf, withActors } from './util'

/*
 * Project and personal Memory, in the shapes of foreground_memory (project) and
 * foreground_user_memory (personal): `{selection?, native:{state, memories|memory|hits}}`.
 */
let seq = 0
function memory(title: string, body: string, extra: Partial<Memory> & { minutes: number }): Memory {
  const { minutes, ...rest } = extra
  return {
    id: `01JF3M${String(++seq).padStart(4, '0')}ABCDEFGHJKMNPQRS`.slice(0, 26),
    revision: 1,
    title,
    body,
    attributes: { classification: 'fact', mandatory: false, important: false },
    tags: [],
    references: [],
    created_by: ACTOR.claude,
    updated_by: ACTOR.claude,
    created_at: at(minutes + 120),
    updated_at: at(minutes),
    ...rest,
  }
}

const seed = (): Record<string, Memory[]> => ({
  [PROJECT.code]: [
    memory('One cargo build at a time', 'Run every cargo command through the build gate with `CARGO_BUILD_JOBS=8`. Parallel builds ran the machine out of memory.', {
      minutes: 35,
      attributes: { classification: 'correction', mandatory: true, important: true },
      tags: ['build', 'cargo'],
    }),
    memory('Fonts are self-hosted', 'The UI must work offline: fonts come from `@fontsource`, never a CDN.', {
      minutes: 95,
      attributes: { classification: 'convention', mandatory: false, important: true },
      tags: ['ui'],
    }),
    memory('Prefer mature crates over hand-rolled code', 'Use tokio, tower, sqlx, moka… before writing your own.', {
      minutes: 60 * 6,
      updated_by: ACTOR.human,
      attributes: { classification: 'decision', mandatory: false, important: false },
      tags: ['rust'],
    }),
    memory('AST search defaults to hybrid', 'Hybrid falls back to text matches when the embedding model is not installed.', {
      minutes: 60 * 50,
      updated_by: ACTOR.codex,
      tags: ['ast', 'search'],
    }),
  ],
  user: [
    memory('I prefer small commits', 'Commit each focused change on its own.', { minutes: 60 * 30, tags: ['workflow'], updated_by: ACTOR.human, created_by: ACTOR.human }),
  ],
})

let db = seed()
export function resetMemories() {
  db = seed()
}

/** A project's memories (by project id) or the personal ones (`user`), for the unified search mock. */
export function memoryRecords(key: string): Memory[] {
  return db[key] ?? []
}

type Input = { id?: string; text?: string; classification?: string; tag?: string; mandatory?: boolean; important?: boolean; filter?: Input } & Partial<Memory>

function matches(m: Memory, filter: Input = {}) {
  return (
    (!filter.classification || m.attributes.classification === filter.classification) &&
    (!filter.tag || m.tags.includes(filter.tag)) &&
    (filter.mandatory === undefined || m.attributes.mandatory === filter.mandatory) &&
    (filter.important === undefined || m.attributes.important === filter.important)
  )
}

function routes(base: string, scopeOf: (body: { selection?: { project_id?: string } }) => string) {
  const list = (body: { selection?: { project_id?: string } }) => (db[scopeOf(body)] ??= [])
  return [
    http.post(
      `${base}/list`,
      data((body) => {
        if (empty()) return HttpResponse.json({ native: { state: 'no_corpus' } })
        const input = (body.input ?? {}) as Input
        return HttpResponse.json(withActors({ native: { state: 'published', memories: list(body).filter((m) => matches(m, input)) } }))
      }),
    ),
    http.post(
      `${base}/search`,
      data((body) => {
        const input = (body.input ?? {}) as Input
        const text = (input.text ?? '').toLowerCase()
        const hits = list(body)
          .filter((m) => matches(m, input.filter) && `${m.title} ${m.body} ${m.tags.join(' ')}`.toLowerCase().includes(text))
          .map((m, i) => ({ current: m, matched: m, location: { kind: 'current' }, deleted: false, score: 3 - i * 0.2 }))
        return HttpResponse.json(withActors({ native: { mode: 'fts', state: 'published', total_hits: hits.length, hits } }))
      }),
    ),
    http.post(
      `${base}/get`,
      data((body) => {
        const id = (body.input as Input | undefined)?.id
        const found = list(body).find((m) => m.id === id)
        return found ? HttpResponse.json(withActors({ native: { memory: found } })) : fail(404, 'memory_not_found')
      }),
    ),
    http.post(
      `${base}/history`,
      data((body) => {
        const id = (body.input as Input | undefined)?.id
        const found = list(body).find((m) => m.id === id)
        if (!found) return fail(404, 'memory_not_found')
        const first = { ...found, revision: 1, title: found.revision > 1 ? `${found.title} (draft)` : found.title, updated_at: found.created_at }
        const revisions = found.revision > 1 ? [{ actor: found.updated_by, operation: { Update: {} }, before: first, after: found }] : []
        return HttpResponse.json(withActors({ native: { creation: { actor: found.created_by, memory: first }, current: found, deleted: false, revisions } }))
      }),
    ),
    http.post(
      `${base}/create`,
      data((body) => {
        const input = (body.input ?? {}) as Input
        if (!input.title?.trim() || !input.body?.trim()) return fail(400, 'invalid_arguments')
        const created = memory(input.title, input.body, {
          minutes: 0,
          created_by: ACTOR.human,
          updated_by: ACTOR.human,
          tags: input.tags ?? [],
          attributes: {
            classification: (input.classification as Memory['attributes']['classification']) ?? null,
            mandatory: input.mandatory ?? false,
            important: input.important ?? false,
          },
        })
        list(body).unshift(created)
        return HttpResponse.json({ id: created.id, revision: 1 })
      }),
    ),
    http.post(
      `${base}/update`,
      data((body) => {
        const input = (body.input ?? {}) as Input
        const found = list(body).find((m) => m.id === input.id)
        if (!found) return fail(404, 'memory_not_found')
        Object.assign(found, {
          title: input.title ?? found.title,
          body: input.body ?? found.body,
          tags: input.tags ?? found.tags,
          attributes: {
            classification: input.classification ?? found.attributes.classification,
            mandatory: input.mandatory ?? found.attributes.mandatory,
            important: input.important ?? found.attributes.important,
          },
          revision: found.revision + 1,
          updated_by: ACTOR.human,
          updated_at: Date.now(),
        })
        return HttpResponse.json({ id: found.id, revision: found.revision })
      }),
    ),
    http.post(
      `${base}/delete`,
      data((body) => {
        const id = (body.input as Input | undefined)?.id
        const items = list(body)
        const index = items.findIndex((m) => m.id === id)
        if (index < 0) return fail(404, 'memory_not_found')
        const [removed] = items.splice(index, 1)
        return HttpResponse.json({ id: removed!.id, revision: removed!.revision + 1 })
      }),
    ),
  ]
}

export const memoryHandlers = [...routes('/api/memory', (body) => projectOf(body)), ...routes('/api/user-memory', () => 'user')]
