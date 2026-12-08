import { http, HttpResponse } from 'msw'
import { mockMode, mockScenario } from './control'
import { captureLiveAnswer } from './answers'
import { PROJECT } from './fixtures/ids'
import { data, fail } from './util'

/*
 * Live search (source_server/local_ui/live.rs; Broker: knowledge_live): the default agent,
 * sessions and transcripts. A new session answers at once with a scripted transcript that uses
 * two modules.
 */
const DRIVABLE = ['claude', 'codex', 'cursor', 'kiro-v3', 'opencode', 'copilot']

/** The default agent as GET /api/capabilities reports it; the "no_agent" scenario picks Zed. */
export function mockAgent() {
  if (mockScenario() === 'no_agent') {
    return {
      binding: 'zed',
      name: 'Zed',
      available: false,
      unavailable: 'agent_has_no_driver',
      message:
        'Zed has no headless mode Graphit can drive. Agents that can: Claude Code (claude), OpenAI Codex (codex), Cursor (cursor), Kiro (kiro-v3), OpenCode (opencode), GitHub Copilot (copilot). Choose one with `graphit init --agent <id>`.',
      drivable: DRIVABLE,
    }
  }
  return mockMode() === 'broker'
    ? { binding: 'kiro-v3', name: 'Kiro', available: true, drivable: DRIVABLE }
    : { binding: 'claude', name: 'Claude Code', available: true, drivable: DRIVABLE }
}

function mockModels() {
  return mockMode() === 'broker'
    ? [
        { id: 'claude-sonnet-4.5', name: 'Claude Sonnet 4.5' },
        { id: 'claude-haiku-4.5', name: 'Claude Haiku 4.5' },
      ]
    : [
        { id: 'sonnet', name: 'Sonnet' },
        { id: 'opus', name: 'Opus' },
        { id: 'haiku', name: 'Haiku' },
      ]
}

const hubRef = (type: string, id: string) => ({ source: 'hub', type, id, version: '1.0.0' })
type Event = { sequence: string; turn_id: string | null; data: Record<string, unknown> }
const sessions = new Map<string, { session: Record<string, unknown>; events: Event[] }>()

export function resetLive() {
  sessions.clear()
}

function answer(turn: string, prompt: string, from: number, session?: Record<string, unknown>): Event[] {
  const text = `Search runs in [search_entities](graphit:symbol/${PROJECT.code}/${encodeURIComponent('fn:crates/graphit-ast/src/entity_search.rs#search_entities')}); it defaults to hybrid because of [this memory](graphit:memory/${PROJECT.code}/01JF3M0004ABCDEFGHJKMNPQRS).`
  // The completed turn is kept as the asker's Answer (live_answers.rs), before the turn ends.
  const project = (session?.project ?? { project_id: PROJECT.code, project_version: 'simplify' }) as { project_id: string; project_version: string }
  const saved = captureLiveAnswer({
    session: String(session?.id ?? turn),
    turn,
    project: project.project_id,
    version: project.project_version,
    binding: String(session?.binding ?? 'claude'),
    model: String(session?.model ?? ''),
    question: prompt,
    document: text,
  })
  const steps: Array<Record<string, unknown>> = [
    { type: 'state', state: 'running' },
    { type: 'prompt', text: prompt },
    { type: 'tool_use', tool_call_id: `${turn}-1`, name: 'mcp__graphit__graphit_ast_search', title: 'graphit_ast_search', input: { query: 'search_entities', project: PROJECT.code } },
    { type: 'tool_result', tool_call_id: `${turn}-1`, output: [{ type: 'text', text: 'search_entities  crates/graphit-ast/src/entity_search.rs:12' }], is_error: false },
    { type: 'tool_use', tool_call_id: `${turn}-2`, name: 'mcp__graphit__graphit_memory_search', title: 'graphit_memory_search', input: { text: 'hybrid search', project: PROJECT.code } },
    { type: 'tool_result', tool_call_id: `${turn}-2`, output: 'AST search defaults to hybrid', is_error: false },
    { type: 'text', text },
    { type: 'answer', answer_id: saved.id, revision: saved.revision, saved: true },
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
  http.get('/api/live/agents', data(() => HttpResponse.json({ agents: [{ ...mockAgent(), models: mockModels() }] }))),
  http.get(
    '/api/live/artifacts',
    data(() =>
      HttpResponse.json({
        entries: [
          { id: 'payments', name: 'payments', project_name: 'Aster Payments', type: 'context', ref: hubRef('context', 'payments') },
          { id: 'delivery', name: 'delivery', project_name: 'Aster Delivery', type: 'context', ref: hubRef('context', 'delivery') },
          { id: 'graphit-live', name: 'Live search agent', type: 'agent', ref: hubRef('agent', 'graphit-live') },
        ],
        projects: [{ project_id: PROJECT.code, project_version: 'main' }],
        bindings: [{ ...mockAgent(), models: mockModels() }],
      }),
    ),
  ),
  http.get('/api/live/sessions', data(() => HttpResponse.json({ sessions: [...sessions.values()].map((s) => s.session).reverse() }))),
  http.post(
    '/api/live/sessions',
    data((body) => {
      const input = body as unknown as {
        request_id: string
        sources?: Array<{ project_id: string; project_version: string }>
        project?: { project_id: string; project_version: string }
        artifacts?: Array<Record<string, unknown>>
        contexts?: Array<Record<string, unknown>>
        model: string
        title?: string
        prompt: string
        binding: string
      }
      // Broker sessions name one project and the Hub contexts to read.
      if (input.project && input.artifacts?.length) input.sources = [input.project]
      if (!input.prompt || !input.sources?.length) return fail(400, 'invalid_arguments')
      const now = new Date().toISOString()
      sessions.set(input.request_id, {
        session: {
          id: input.request_id,
          project: input.sources[0],
          binding: input.binding,
          agent: { source: 'local', type: 'agent', id: 'graphit-live', version: '1' },
          artifacts: input.artifacts ?? [
            ...input.sources.map((s) => ({ source: 'local', project_id: s.project_id, type: 'project', id: s.project_id === PROJECT.code ? 'graphit-code' : s.project_id, version: s.project_version })),
            ...(input.contexts ?? []),
          ],
          title: input.title ?? null,
          model: input.model,
          state: 'ready',
          cursor: { generation: 'ab12', sequence: '0' },
          created_at: now,
          updated_at: now,
        },
        events: [],
      })
      update(input.request_id, answer(input.request_id, input.prompt, 0, sessions.get(input.request_id)!.session))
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
    update(id, answer(input.turn_id, input.text, entry.events.length, entry.session))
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
