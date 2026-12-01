import { http, HttpResponse } from 'msw'
import { ACTOR, SESSION, ns } from './fixtures/ids'
import { fail, projectOf, type Body } from './util'

/*
 * Broker presence (browser_auth/now.rs): `POST /api/now/web/subscribe` streams one JSON line
 * per snapshot. The installations share the project's Broker task store, so each one that can
 * read it reports every record in progress: this installation's agents' session, a teammate's
 * (whose installation may stop while the record stays in progress), and a stale one of an
 * installation that is gone. The Broker names the person each installation belongs to; an older
 * Broker names nobody. Tests drive the open streams through `presence`.
 */
export const INSTANCE = { mine: '01JF2K7M9P3Q5R7S9T1V3W5X7Y', teammate: '01JF2K8N0Q4R6S8T0V2W4X6Y8Z', idle: '01JF2K9P1R5S7T9V1W3X5Y7Z9A' }
export const TEAMMATE_AGENTS = '01JB4QR5T8Y1U4I7O0P3A6S9DF'
export const TEAMMATE_SESSION = { id: '01JDA1B2C3D4E5F6G7H8J9K0MN', task: '01JDA1C3D4E5F6G7H8J9K0M1NP' }
/** The agents of an installation that is no longer online; their session stayed in progress. */
const GONE_AGENTS = '01JB4QS6V9Z2X5C8B1N4M7Q0WE'

const section = <T,>(items: T[]) => ({ availability: 'available', items, total: items.length, has_more: false, error: null })
const failed = { availability: 'failed', items: [], total: null, has_more: null, error: 'unavailable' }

function instance(id: string, person: string, sessions: unknown[], tasks: unknown[], unreadable = false) {
  return {
    instance_id: id,
    version: 'main',
    ...(state.olderBroker ? {} : { person }),
    now: {
      project_id: '',
      generated_at: ns(0),
      sections: unreadable
        ? { sessions: failed, tasks: failed, memories: failed, knowledge: section([]) }
        : { sessions: section(sessions), tasks: section(tasks), memories: section([]), knowledge: section([]) },
    },
  }
}

const initial = () => ({ teammate: true, idleUnreadable: false, olderBroker: false, failNext: 0 })
let state = initial()
const streams = new Set<ReadableStreamDefaultController<Uint8Array>>()

function snapshot(body: Body) {
  const project = projectOf(body)
  // The shared store: what every installation that can read it reports.
  const sessions = [
    { id: SESSION.ui, title: 'New web UI for graphit-code', owner: ACTOR.claude, updated_at: ns(4), completed_tasks: 3, total_tasks: 6 },
    { id: TEAMMATE_SESSION.id, title: 'Courier ETA estimates', owner: TEAMMATE_AGENTS, updated_at: ns(1), completed_tasks: 1, total_tasks: 3 },
    { id: '01JDA2D4E5F6G7H8J9K0M1N2PQ', title: 'Stale warehouse import', owner: GONE_AGENTS, updated_at: ns(9), completed_tasks: 0, total_tasks: 2 },
  ]
  const tasks = [{ id: TEAMMATE_SESSION.task, session_id: TEAMMATE_SESSION.id, title: 'Cap surge pricing per zone', owner: TEAMMATE_AGENTS, updated_at: ns(1) }]
  const instances = [
    instance(INSTANCE.mine, 'Ana', sessions, tasks),
    ...(state.teammate ? [instance(INSTANCE.teammate, 'Carla', sessions, tasks)] : []),
    // A third installation is online with nothing of its own in progress.
    instance(INSTANCE.idle, 'Dana', sessions, tasks, state.idleUnreadable),
  ].map((i) => ({ ...i, now: { ...i.now, project_id: project } }))
  return {
    selection: body.selection,
    snapshot: { type: 'snapshot', project_id: project, instances },
    viewer: { instance_id: INSTANCE.mine, actor_id: ACTOR.human },
    agents: { [INSTANCE.mine]: ACTOR.claude, ...(state.teammate ? { [INSTANCE.teammate]: TEAMMATE_AGENTS } : {}), [INSTANCE.idle]: '01JB4QT7W0A3S6D9F2G5H8J1KR' },
  }
}

const encoder = new TextEncoder()
let lastBody: Body = {}

/** Test controls for the open presence streams. */
export const presence = {
  /** The teammate's installation stops (its daemon is gone) and every stream is told. */
  teammateStops() {
    state.teammate = false
    this.publish()
  },
  /** The idle installation can no longer read its sessions (its store fails). */
  idleUnreadable() {
    state.idleUnreadable = true
    this.publish()
  },
  /** The Broker predates naming people: instances carry no person. */
  olderBroker() {
    state.olderBroker = true
    this.publish()
  },
  publish() {
    const line = encoder.encode(JSON.stringify(snapshot(lastBody)) + '\n')
    streams.forEach((controller) => controller.enqueue(line))
  },
  /** The server ends every open stream, as it does when the access token renews. */
  endStreams() {
    streams.forEach((controller) => controller.close())
    streams.clear()
  },
  /** The next `count` connections fail with a 502. */
  failNext(count: number) {
    state.failNext = count
  },
}

export function resetPresence() {
  state = initial()
  streams.clear()
}

export const presenceHandlers = [
  http.post('/api/now/web/subscribe', async ({ request }) => {
    if (request.headers.get('x-graphit-request') !== 'ui') return fail(403, 'local_origin_required')
    if (state.failNext > 0) {
      state.failNext -= 1
      return HttpResponse.json({ error: 'now_subscription_failed' }, { status: 502 })
    }
    const body = (await request.json()) as Body
    if (!body.selection?.project_id) return HttpResponse.json({ error: 'now_selection_unavailable' }, { status: 400 })
    lastBody = body
    let owned: ReadableStreamDefaultController<Uint8Array> | undefined
    let timer: ReturnType<typeof setInterval> | undefined
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        owned = controller
        streams.add(controller)
        controller.enqueue(encoder.encode(JSON.stringify(snapshot(body)) + '\n'))
        // The dev server re-sends like a publisher's 15 s cadence; tests drive changes themselves.
        if (import.meta.env.MODE !== 'test') timer = setInterval(() => controller.enqueue(encoder.encode(JSON.stringify(snapshot(body)) + '\n')), 15_000)
      },
      cancel() {
        clearInterval(timer)
        if (owned) streams.delete(owned)
      },
    })
    return new HttpResponse(stream, { headers: { 'Content-Type': 'application/x-ndjson' } })
  }),
]
