import { http, HttpResponse } from 'msw'
import type { Answer, AnswerChange, AnswerOrigin, AnswerRevision, AnswerThreadEntry, AnswerTurn, RefineStatus } from '@/api/schemas'
import { ACTOR, PROJECT, at } from './fixtures/ids'
import { projectSelection } from './fixtures/projects'
import { data, fail, projectOf, withActors, type Body } from './util'

/*
 * Answers in the shapes of foreground_answers (`/api/answers/*` shared with the selected project,
 * `/api/user-answers/*` personal) and answer_refine (`POST /api/answers/refine` and its event
 * stream). Quote offsets are UTF-8 byte offsets, as the daemon counts them. The signed-in person
 * is `ACTOR.human`: they shared one of the project's Answers and may unshare only that one.
 */
const ME = ACTOR.human

type Stored = { answer: Answer; revisions: AnswerRevision[]; thread: AnswerThreadEntry[]; deleted: boolean }
type Job = { status: RefineStatus; events: Array<{ sequence: string; turn_id: string; data: object }> }

const encoder = new TextEncoder()
const decoder = new TextDecoder()
/** The text between two UTF-8 byte offsets, or null when they don't fall on characters. */
export function utf8Slice(text: string, start: number, end: number): string | null {
  const bytes = encoder.encode(text)
  if (start < 0 || end > bytes.length || start > end) return null
  const slice = decoder.decode(bytes.slice(start, end))
  return encoder.encode(slice).length === end - start ? slice : null
}
function utf8Splice(text: string, start: number, end: number, replacement: string): string {
  const bytes = encoder.encode(text)
  return decoder.decode(bytes.slice(0, start)) + replacement + decoder.decode(bytes.slice(end))
}

let seq = 0
const newId = () => `01JH${String(++seq).padStart(4, '0')}A${Date.now().toString(36).toUpperCase()}ZZZZZZZZZZZZZ`.slice(0, 26)

function stored(question: string, document: string, origin: AnswerOrigin, by: string, minutes: number, id = newId()): Stored {
  const created = at(minutes)
  const answer: Answer = {
    id,
    scope: { kind: 'user' },
    revision: 1,
    title: question.length > 120 ? `${question.slice(0, 119)}…` : question,
    question,
    document,
    origin,
    shared_from: null,
    turn_count: 0,
    references: [],
    reference_generation: 0,
    created_by: by,
    updated_by: by,
    created_at: created,
    updated_at: created,
  }
  return {
    answer,
    revisions: [{ revision: 1, by, at: created, change: { kind: 'created' }, title: answer.title, document }],
    thread: [{ kind: 'question', revision: 1, by, at: created, question, origin }],
    deleted: false,
  }
}

function revise(entry: Stored, by: string, change: AnswerChange, document: string, when = Date.now()) {
  const revision = entry.answer.revision + 1
  entry.answer = { ...entry.answer, revision, document, updated_by: by, updated_at: when }
  entry.revisions.push({ revision, by, at: when, change, title: entry.answer.title, document })
  if (change.kind === 'turn') {
    entry.answer.turn_count += 1
    entry.thread.push({ kind: 'turn', revision, by, at: when, turn: change.turn })
  }
  if (change.kind === 'share') entry.thread.push({ kind: 'share', revision, by, at: when, share: change.share })
  if (change.kind === 'deleted') entry.deleted = true
}

const RETRIES = `Webhook retries — how they are scheduled

Failed deliveries are retried **three times** by the queue worker, with an exponential back-off that starts at 30 seconds.

- The worker reads \`retry_policy\` from the project settings.
- A delivery that still fails is marked *dead* and shown in the dashboard.

See [the worker](graphit:symbol/${PROJECT.code}/fn%3Asrc%2Fworker.rs%23retry) for the code.`

function seed() {
  const live: AnswerOrigin = {
    kind: 'live',
    live_session_id: '01JH0LIVE0SESSION000000000',
    turn_id: 'turn-1',
    project_id: PROJECT.code,
    project_version: 'simplify',
    binding: 'claude',
    model: 'sonnet',
    contexts: [`project:${PROJECT.code}@simplify`],
  }
  const first = RETRIES.replace('back-off that starts at 30 seconds', 'back-off')
  const retries = stored('How are webhook retries scheduled?', first, live, ME, 60 * 26, '01JH1A2B3C4D5E6F7G8H9JKMNP')
  const start = encoder.encode(first.slice(0, first.indexOf('back-off'))).length
  const turn: AnswerTurn = {
    turn_id: 'seed-turn-1',
    intent: 'expand',
    instruction: 'Say when the back-off starts.',
    quote: { text: 'back-off', start, end: start + 'back-off'.length },
    reply: 'Added the first delay: 30 seconds.',
    binding: 'claude',
    model: 'sonnet',
    from_revision: 1,
    to_revision: 2,
  }
  revise(retries, ME, { kind: 'turn', turn }, RETRIES, at(60 * 25))
  const hybrid = stored(
    'Why does AST search default to hybrid?',
    'Hybrid search ranks code by words **and** meaning, so it still finds symbols when the words differ. Without an embedding model it falls back to words only and says so.',
    { kind: 'agent', binding: 'codex', session_id: null },
    ACTOR.codex,
    60 * 50,
  )
  const gate = stored(
    'Where is the build gate configured?',
    'The build gate lives in `scripts/build-gate.sh`. It runs one cargo process at a time with `CARGO_BUILD_JOBS=8`.',
    { kind: 'ui' },
    ME,
    60 * 72,
  )
  const releases = stored(
    'How are releases tagged?',
    'Releases are tagged `vMAJOR.MINOR.PATCH` from `main` after the pre-push checks pass.',
    { kind: 'cli' },
    ACTOR.codex,
    60 * 90,
  )
  const shared = (entry: Stored, by: string, minutes: number) => {
    const when = at(minutes)
    entry.answer = { ...entry.answer, scope: { kind: 'project', project_id: PROJECT.code, version: 'simplify' } }
    const share = { action: 'shared' as const, by, at: when, project_id: PROJECT.code, project_version: 'simplify', source_revision: entry.answer.revision }
    revise(entry, by, { kind: 'share', share }, entry.answer.document, when)
    entry.answer.shared_from = { user_answer_id: entry.answer.id, user_revision: entry.answer.revision - 1, shared_by: by, shared_at: when }
    return entry
  }
  return {
    user: new Map([retries, hybrid].map((entry) => [entry.answer.id, entry])),
    project: { [PROJECT.code]: new Map([shared(gate, ME, 60 * 70), shared(releases, ACTOR.codex, 60 * 80)].map((entry) => [entry.answer.id, entry])) } as { [project: string]: Map<string, Stored> },
    jobs: new Map<string, Job>(),
  }
}

let db = seed()
export function resetAnswers() {
  db = seed()
}

function store(scope: 'user' | 'project', body: Body): Map<string, Stored> {
  if (scope === 'user') return db.user
  return (db.project[projectOf(body)] ??= new Map())
}

/** Personal or shared Answers, newest first, for the unified search mock. */
export function answerRecords(scope: 'user' | 'project', project: string): Answer[] {
  const records = scope === 'user' ? db.user : (db.project[project] ?? new Map<string, Stored>())
  return [...records.values()].filter((entry) => !entry.deleted).map((entry) => entry.answer)
}

/** A completed Live turn, kept as the asker's Answer (live_answers.rs). */
export function captureLiveAnswer(input: { session: string; turn: string; project: string; version: string; binding: string; model: string; question: string; document: string }) {
  const origin: AnswerOrigin = {
    kind: 'live',
    live_session_id: input.session,
    turn_id: input.turn,
    project_id: input.project,
    project_version: input.version,
    binding: input.binding,
    model: input.model || null,
    contexts: [],
  }
  const entry = stored(input.question, input.document, origin, ME, 0)
  db.user.set(entry.answer.id, entry)
  return entry.answer
}

const summary = ({ document: _d, references: _r, reference_generation: _g, ...rest }: Answer) => rest
const snippet = (text: string) => {
  const collapsed = text.split(/\s+/).join(' ')
  return collapsed.length > 320 ? `${collapsed.slice(0, 320)}…` : collapsed
}
type Input = { id?: string; text?: string; revision?: number; thread?: boolean; history?: boolean; state?: string; limit?: number; offset?: number }
const input = (body: Body) => (body.input ?? {}) as Input
const written = (entry: Stored, scope: 'user' | 'project', extra: object = {}) =>
  HttpResponse.json({ id: entry.answer.id, scope, revision: entry.answer.revision, title: entry.answer.title, ...extra })

function routes(scope: 'user' | 'project') {
  const base = scope === 'user' ? '/api/user-answers' : '/api/answers'
  const live = (body: Body, id?: string) => {
    const entry = id ? store(scope, body).get(id) : undefined
    return entry && !entry.deleted ? entry : undefined
  }
  const stale = (entry: Stored, revision?: number) =>
    revision !== undefined && revision !== entry.answer.revision
      ? fail(409, 'answer_changed', `the Answer is at revision ${entry.answer.revision}, not ${revision}: read it again`)
      : null
  return [
    http.post(
      `${base}/list`,
      data((body) => {
        const answers = [...store(scope, body).values()]
          .filter((entry) => !entry.deleted)
          .map((entry) => entry.answer)
          .sort((a, b) => b.updated_at - a.updated_at)
        return HttpResponse.json(withActors({ answers: answers.map(summary), total: answers.length, next_offset: null, next_cursor: null }))
      }),
    ),
    http.post(
      `${base}/search`,
      data((body) => {
        const words = (input(body).text ?? '').toLowerCase().split(/\s+/).filter(Boolean)
        const hits = [...store(scope, body).values()]
          .filter((entry) => !entry.deleted)
          .map((entry) => entry.answer)
          .filter((a) => words.some((word) => `${a.title} ${a.question} ${a.document}`.toLowerCase().includes(word)))
          .map((a, i) => ({
            id: a.id,
            scope,
            revision: a.revision,
            title: a.title,
            question: a.question,
            snippet: snippet(a.document),
            score: 1 / (61 + i),
            matched_revision: a.revision,
            shared_from: a.shared_from,
            updated_by: a.updated_by,
            created_at: a.created_at,
            updated_at: a.updated_at,
          }))
        return HttpResponse.json(withActors({ mode: 'fts', total: hits.length, hits }))
      }),
    ),
    http.post(
      `${base}/get`,
      data((body) => {
        const entry = live(body, input(body).id)
        if (!entry) return fail(404, 'answer_not_found')
        return HttpResponse.json(
          withActors({ answer: entry.answer, ...(input(body).thread ? { thread: entry.thread } : {}), ...(input(body).history ? { revisions: entry.revisions } : {}) }),
        )
      }),
    ),
    http.post(
      `${base}/history`,
      data((body) => {
        const entry = store(scope, body).get(input(body).id ?? '')
        if (!entry) return fail(404, 'answer_not_found')
        return HttpResponse.json(withActors({ answer: entry.answer, deleted: entry.deleted, revisions: entry.revisions }))
      }),
    ),
    http.post(
      `${base}/delete`,
      data((body) => {
        const entry = live(body, input(body).id)
        if (!entry) return fail(404, 'answer_not_found')
        const refused = stale(entry, input(body).revision)
        if (refused) return refused
        revise(entry, ME, { kind: 'deleted', reason: 'deleted' }, entry.answer.document)
        return written(entry, scope, { deleted: true })
      }),
    ),
    http.post(
      `${base}/shares`,
      data((body) => {
        const project = projectOf(body)
        const state = input(body).state ?? 'all'
        const projectAnswers = [...(db.project[project]?.values() ?? [])].filter((entry) => !entry.deleted && entry.answer.shared_from)
        // Mine: private ones, and those I shared (their personal copy is gone, the project one lives).
        const mine = [
          ...[...db.user.values()].filter((entry) => !entry.deleted).map((entry) => ({ answer: summary(entry.answer), state: 'private' })),
          ...projectAnswers
            .filter((entry) => entry.answer.shared_from!.shared_by === ME)
            .map((entry) => ({ answer: summary(entry.answer), state: 'shared', project_id: project, project_version: 'simplify', shared_at: entry.answer.shared_from!.shared_at })),
        ].filter((item) => state === 'all' || item.state === state)
        const shared = projectAnswers.map((entry) => ({ answer: summary(entry.answer), shared_by: entry.answer.shared_from!.shared_by, shared_at: entry.answer.shared_from!.shared_at }))
        return HttpResponse.json(withActors({ mine, mine_total: mine.length, project: shared, project_total: shared.length }))
      }),
    ),
    http.post(
      `${base}/share`,
      data((body) => {
        const entry = db.user.get(input(body).id ?? '')
        if (!entry || entry.deleted) return fail(404, 'answer_not_found')
        const refused = stale(entry, input(body).revision)
        if (refused) return refused
        const project = projectOf(body)
        const version = projectSelection(project).project_version ?? 'main'
        const copy: Stored = structuredClone(entry)
        copy.answer.scope = { kind: 'project', project_id: project, version }
        const now = Date.now()
        revise(copy, ME, { kind: 'share', share: { action: 'shared', by: ME, at: now, project_id: project, project_version: version, source_revision: entry.answer.revision } }, entry.answer.document, now)
        copy.answer.shared_from = { user_answer_id: entry.answer.id, user_revision: entry.answer.revision, shared_by: ME, shared_at: now }
        store('project', body).set(copy.answer.id, copy)
        revise(entry, ME, { kind: 'deleted', reason: `shared:${project}:${version}:${entry.answer.id}` }, entry.answer.document, now)
        return written(copy, 'project')
      }),
    ),
    http.post(
      `${base}/unshare`,
      data((body) => {
        const shared = store('project', body).get(input(body).id ?? '')
        if (!shared || shared.deleted) return fail(404, 'answer_not_found')
        if (shared.answer.shared_from?.shared_by !== ME) return fail(403, 'not_sharer', 'only the user who shared this Answer may unshare it')
        const refused = stale(shared, input(body).revision)
        if (refused) return refused
        const project = projectOf(body)
        const back: Stored = structuredClone(shared)
        back.answer.scope = { kind: 'user' }
        back.deleted = false
        const now = Date.now()
        revise(back, ME, { kind: 'share', share: { action: 'unshared', by: ME, at: now, project_id: project, project_version: 'simplify', source_revision: shared.answer.revision } }, shared.answer.document, now)
        back.answer.shared_from = null
        db.user.set(back.answer.id, back)
        revise(shared, ME, { kind: 'deleted', reason: `unshared:${shared.answer.id}` }, shared.answer.document, now)
        return written(back, 'user')
      }),
    ),
  ]
}

type Refine = { id?: string; scope?: 'user' | 'project'; revision?: number; turn_id?: string; intent?: AnswerTurn['intent']; instruction?: string; quote?: { text: string; start: number; end: number } }

/** What the scripted agent writes: the passage's new text (or the whole document) and its reply. */
function agent(request: Required<Pick<Refine, 'intent' | 'instruction'>> & Refine, document: string) {
  const instruction = request.instruction.trim().replace(/\.$/, '')
  if (request.intent === 'ask') return { reply: `About that: ${instruction.toLowerCase()} — the Answer already covers it.`, document }
  const quote = request.quote
  if (quote) {
    const text = request.intent === 'correct' ? instruction : request.intent === 'clarify' ? `${quote.text} (that is, ${instruction})` : `${quote.text}. ${instruction}`
    return { reply: `Changed “${quote.text}” as asked.`, document: utf8Splice(document, quote.start, quote.end, text) }
  }
  return { reply: 'Rewrote the Answer as asked.', document: `${document}\n\n${instruction}.` }
}

export const answerHandlers = [
  ...routes('project'),
  ...routes('user'),
  http.post(
    '/api/answers/refine',
    data((body) => {
      const request = input(body) as Refine
      const scope = request.scope ?? 'user'
      if (!request.id || !request.intent || !request.instruction?.trim() || !request.turn_id) return fail(400, 'invalid_arguments')
      const entry = store(scope, body).get(request.id)
      if (!entry || entry.deleted) return fail(404, 'answer_not_found')
      const existing = db.jobs.get(request.turn_id)
      if (existing) return HttpResponse.json(existing.status, { status: existing.status.state === 'running' ? 202 : 200 })
      if ([...db.jobs.values()].some((job) => job.status.answer_id === request.id && job.status.state === 'running')) {
        return fail(409, 'answer_busy', 'a refinement of this Answer is running')
      }
      if (request.revision !== undefined && request.revision !== entry.answer.revision) return fail(409, 'answer_changed')
      if (request.quote && utf8Slice(entry.answer.document, request.quote.start, request.quote.end) !== request.quote.text) {
        return fail(409, 'answer_changed', 'the quoted passage no longer matches the Answer: read it again')
      }
      const from = entry.answer.revision
      const result = agent({ ...request, intent: request.intent, instruction: request.instruction }, entry.answer.document)
      const turn: AnswerTurn = {
        turn_id: request.turn_id,
        intent: request.intent,
        instruction: request.instruction,
        quote: request.quote ?? null,
        reply: result.reply,
        binding: 'claude',
        model: null,
        from_revision: from,
        to_revision: from + 1,
      }
      revise(entry, ME, { kind: 'turn', turn }, result.document)
      const status: RefineStatus = { turn_id: request.turn_id, answer_id: request.id, scope, from_revision: from, state: 'running' }
      const steps: object[] = [
        { type: 'state', state: 'running' },
        { type: 'prompt', text: request.instruction },
        { type: 'tool_use', tool_call_id: `${request.turn_id}-1`, name: 'graphit_answer_get', title: 'graphit_answer_get', input: { id: request.id } },
        { type: 'tool_result', tool_call_id: `${request.turn_id}-1`, output: 'ok', is_error: false },
        { type: 'text', text: result.reply },
        { type: 'refined', answer_id: request.id, revision: from + 1, reply: result.reply },
        { type: 'turn_done', outcome: 'completed', joined: true, clean: true },
        { type: 'state', state: 'ready' },
      ]
      db.jobs.set(request.turn_id, {
        status,
        events: steps.map((step, i) => ({ sequence: String(i + 1), turn_id: request.turn_id!, data: step })),
      })
      return HttpResponse.json(status, { status: 202 })
    }),
  ),
  // The whole run at once: opened, every step, closed with the new revision.
  http.get('/api/answers/refine/:turn/events', ({ params }) => {
    const job = db.jobs.get(String(params.turn))
    if (!job) return fail(404, 'refine_not_found')
    const opened = job.status
    job.status = { ...job.status, state: 'completed', revision: job.status.from_revision + 1, reply: (job.events.find((e) => (e.data as { type: string }).type === 'refined')?.data as { reply: string }).reply }
    const frames = [
      `event: opened\ndata: ${JSON.stringify(opened)}\n\n`,
      ...job.events.map((event) => `event: event\ndata: ${JSON.stringify(event)}\n\n`),
      `event: closed\ndata: ${JSON.stringify(job.status)}\n\n`,
    ]
    return new HttpResponse(frames.join(''), { headers: { 'Content-Type': 'text/event-stream' } })
  }),
]
