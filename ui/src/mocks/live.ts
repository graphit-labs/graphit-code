import { http, HttpResponse } from 'msw'
import { PROJECT } from './fixtures/ids'
import { data, fail } from './util'

/*
 * Live search in local mode (source_server/local_ui/live.rs): agents, sessions and transcripts.
 * A new session answers at once with a scripted transcript that uses two modules.
 */
type Event = { sequence: string; turn_id: string | null; data: Record<string, unknown> }
const sessions = new Map<string, { session: Record<string, unknown>; events: Event[] }>()

export function resetLive() {
  sessions.clear()
}

function answer(turn: string, prompt: string, from: number): Event[] {
  const steps: Array<Record<string, unknown>> = [
    { type: 'state', state: 'running' },
    { type: 'prompt', text: prompt },
    { type: 'tool_use', tool_call_id: `${turn}-1`, name: 'mcp__graphit__graphit_ast_search', title: 'graphit_ast_search', input: { query: 'search_entities', project: PROJECT.code } },
    { type: 'tool_result', tool_call_id: `${turn}-1`, output: [{ type: 'text', text: 'search_entities  crates/graphit-ast/src/entity_search.rs:12' }], is_error: false },
    { type: 'tool_use', tool_call_id: `${turn}-2`, name: 'mcp__graphit__graphit_memory_search', title: 'graphit_memory_search', input: { text: 'hybrid search', project: PROJECT.code } },
    { type: 'tool_result', tool_call_id: `${turn}-2`, output: 'AST search defaults to hybrid', is_error: false },
    {
      type: 'text',
      text: `Search runs in [search_entities](graphit:symbol/${PROJECT.code}/${encodeURIComponent('fn:crates/graphit-ast/src/entity_search.rs#search_entities')}); it defaults to hybrid because of [this memory](graphit:memory/${PROJECT.code}/01JF3M0004ABCDEFGHJKMNPQRS).`,
    },
    { type: 'turn_done', outcome: 'completed', joined: true, clean: true },
    { type: 'state', state: 'ready' },
  ]
  return steps.map((step, i) => ({ sequence: String(from + i + 1), turn_id: turn, data: step }))
}

function update(id: string, events: Event[]) {
  const entry = sessions.get(id)!
  entry.events.push(...events)
  const last = [...events].reverse().find((e) => e.data.type === 'state')
  entry.session = { ...entry.session, state: last?.data.state ?? entry.session.state, cursor: { generation: 'ab12', sequence: entry.events.at(-1)?.sequence ?? '0' }, updated_at: new Date().toISOString() }
}

export const liveHandlers = [
  http.get('/api/live/agents', data(() => HttpResponse.json({ agents: [{ binding: 'claude', models: ['sonnet', 'opus', 'haiku'], default_model: 'sonnet' }] }))),
  http.get('/api/live/sessions', data(() => HttpResponse.json({ sessions: [...sessions.values()].map((s) => s.session).reverse() }))),
  http.post(
    '/api/live/sessions',
    data((body) => {
      const input = body as unknown as { request_id: string; sources: Array<{ project_id: string; project_version: string }>; model: string; title?: string; prompt: string; binding: string }
      if (!input.prompt || !input.sources?.length) return fail(400, 'invalid_arguments')
      const now = new Date().toISOString()
      sessions.set(input.request_id, {
        session: {
          id: input.request_id,
          project: input.sources[0],
          binding: input.binding,
          agent: { source: 'local', type: 'agent', id: 'graphit-live', version: '1' },
          artifacts: input.sources.map((s) => ({ source: 'local', project_id: s.project_id, type: 'project', id: s.project_id === PROJECT.code ? 'graphit-code' : s.project_id, version: s.project_version })),
          title: input.title ?? null,
          model: input.model,
          state: 'ready',
          cursor: { generation: 'ab12', sequence: '0' },
          created_at: now,
          updated_at: now,
        },
        events: [],
      })
      update(input.request_id, answer(input.request_id, input.prompt, 0))
      return HttpResponse.json(sessions.get(input.request_id)!.session)
    }),
  ),
  http.get('/api/live/sessions/:id', ({ params }) => {
    const entry = sessions.get(String(params.id))
    return entry ? HttpResponse.json({ ...entry, terminal: null }) : fail(404, 'live_session_not_found')
  }),
  http.post('/api/live/sessions/:id/messages', async ({ params, request }) => {
    const id = String(params.id)
    const entry = sessions.get(id)
    if (!entry) return fail(404, 'live_session_not_found')
    const input = (await request.json()) as { turn_id: string; text: string }
    update(id, answer(input.turn_id, input.text, entry.events.length))
    return HttpResponse.json(entry.session)
  }),
  ...(['cancel', 'close'] as const).map((action) =>
    http.post('/api/live/sessions/:id/' + action, ({ params }) => {
      const entry = sessions.get(String(params.id))
      if (!entry) return fail(404, 'live_session_not_found')
      if (action === 'close') update(String(params.id), [{ sequence: String(entry.events.length + 1), turn_id: null, data: { type: 'state', state: 'closed' } }])
      return HttpResponse.json(entry.session)
    }),
  ),
  // The stream sends only the opening frame here; the stored transcript already has the answer.
  http.get('/api/live/sessions/:id/events', ({ params }) => {
    const entry = sessions.get(String(params.id))
    if (!entry) return fail(404, 'live_session_not_found')
    const body = `event: opened\ndata: ${JSON.stringify({ session: entry.session, after: entry.session.cursor, terminal: null })}\n\n`
    return new HttpResponse(body, { headers: { 'Content-Type': 'text/event-stream' } })
  }),
]
