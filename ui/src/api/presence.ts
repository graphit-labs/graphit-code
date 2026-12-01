import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { z } from 'zod'
import { rememberAgentsOf } from './actors'
import { ApiError, post } from './client'
import { useSelection } from './queries'
import { nowSession, nowTask, selection as selectionSchema, sessionRecord, type Selection } from './schemas'

/*
 * Broker presence: what every installation signed in to the project is working on right now.
 * `POST /api/now/web/subscribe` (crates/graphit-app/src/browser_auth/now.rs) answers with one
 * JSON line per change. Each instance is one installation's daemon and the agents using it; an
 * instance leaves the snapshot when its daemon stops publishing.
 */

const section = <T extends z.ZodType>(item: T) =>
  z.object({ availability: z.enum(['available', 'no_corpus', 'failed']), items: z.array(item), total: z.number().nullable() })

export const presenceInstance = z.object({
  instance_id: z.string(),
  version: z.string(),
  /** The display name (or username) of the person whose installation this is; absent when the Broker knows neither. */
  person: z.string().optional(),
  now: z.object({
    generated_at: z.string(),
    sections: z.object({ sessions: section(nowSession), tasks: section(nowTask) }),
  }),
})
export type PresenceInstance = z.infer<typeof presenceInstance>

export const presenceUpdate = z.object({
  selection: selectionSchema,
  snapshot: z.object({ type: z.literal('snapshot'), project_id: z.string(), instances: z.array(presenceInstance) }),
  /** This installation's instance id and the signed-in user's actor here. */
  viewer: z.object({ instance_id: z.string(), actor_id: z.string() }).optional(),
  /** Instance id → the actor its daemon and agents write as. */
  agents: z.record(z.string(), z.string()).optional(),
})
export type PresenceUpdate = z.infer<typeof presenceUpdate>

export type PresenceStatus = 'connecting' | 'live' | 'reconnecting' | 'denied' | 'unavailable'
export type Presence = { status: PresenceStatus; update?: PresenceUpdate }

/** Reconnect delays; tests shorten them. */
export const presenceRetry = { base: 1000, max: 30_000, renew: 500 }

function failure(status: number, body: string): ApiError {
  let code = `http_${status}`
  try {
    const error = (JSON.parse(body) as { error?: string | { code?: string } }).error
    code = (typeof error === 'string' ? error : error?.code) ?? code
  } catch {
    // Not JSON: keep the status code.
  }
  return new ApiError(status, code)
}

/** Reads one subscription until the server ends it; every line is one whole snapshot. */
export async function streamPresence(selection: Selection, signal: AbortSignal, onUpdate: (update: PresenceUpdate) => void): Promise<void> {
  const response = await fetch('/api/now/web/subscribe', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'application/x-ndjson', 'X-Graphit-Request': 'ui' },
    body: JSON.stringify({ selection }),
    signal,
    credentials: 'same-origin',
    cache: 'no-store',
  })
  if (!response.ok) throw failure(response.status, await response.text())
  if (!response.body || response.headers.get('content-type')?.split(';')[0] !== 'application/x-ndjson') {
    throw new ApiError(502, 'invalid_response')
  }
  const reader = response.body.getReader()
  const decoder = new TextDecoder()
  let pending = ''
  const consume = (line: string) => {
    if (!line.trim()) return
    let value: unknown
    try {
      value = JSON.parse(line)
    } catch {
      throw new ApiError(502, 'invalid_response')
    }
    const parsed = presenceUpdate.safeParse(value)
    if (!parsed.success || parsed.data.snapshot.project_id !== selection.project_id || parsed.data.selection.project_id !== selection.project_id) {
      throw new ApiError(502, 'invalid_response')
    }
    onUpdate(parsed.data)
  }
  try {
    for (;;) {
      const { value, done } = await reader.read()
      pending += decoder.decode(value, { stream: !done })
      let end: number
      while ((end = pending.indexOf('\n')) >= 0) {
        consume(pending.slice(0, end))
        pending = pending.slice(end + 1)
      }
      if (done) break
    }
    consume(pending)
  } finally {
    await reader.cancel().catch(() => {})
  }
}

/** Each other person's installation agents, by the person the Broker names. */
function teammatesAgents(update: PresenceUpdate): [actor: string, person: string][] {
  return update.snapshot.instances.flatMap(({ instance_id, person }) => {
    const actor = update.agents?.[instance_id]
    return instance_id !== update.viewer?.instance_id && person && actor ? [[actor, person] as [string, string]] : []
  })
}

const sleep = (ms: number, signal: AbortSignal) =>
  new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms)
    signal.addEventListener('abort', () => (clearTimeout(timer), resolve()), { once: true })
  })

/**
 * Follows the project's presence while mounted. A stream the server ends (its access token
 * renewed) reconnects at once and keeps the last view meanwhile; a failed one drops the view
 * and retries with backoff. Refusals (no access, unknown project) stop.
 */
export function usePresence(selection: Selection | undefined, enabled: boolean): Presence {
  const key = selection && enabled ? JSON.stringify(selection) : ''
  // Kept with the selection it belongs to: another project starts from "connecting".
  const [state, setPresence] = useState<Presence & { key: string }>({ key: '', status: 'connecting' })
  useEffect(() => {
    if (!key) return
    const current = JSON.parse(key) as Selection
    const controller = new AbortController()
    const setState = (next: Presence | ((previous: Presence) => Presence)) =>
      setPresence((previous) => ({ key, ...(typeof next === 'function' ? next(previous.key === key ? previous : { status: 'connecting' }) : next) }))
    void (async () => {
      let attempt = 0
      while (!controller.signal.aborted) {
        let received = false
        try {
          await streamPresence(current, controller.signal, (update) => {
            received = true
            attempt = 0
            rememberAgentsOf(teammatesAgents(update))
            setState({ status: 'live', update })
          })
          if (controller.signal.aborted) return
          setState((previous) => ({ ...previous, status: 'reconnecting' }))
        } catch (error) {
          if (controller.signal.aborted) return
          if (error instanceof ApiError && [400, 401, 403, 404].includes(error.status)) {
            setState({ status: error.status === 401 || error.status === 403 ? 'denied' : 'unavailable' })
            return
          }
          setState({ status: 'reconnecting' })
        }
        const delay = received ? presenceRetry.renew : Math.min(presenceRetry.max, presenceRetry.base * 2 ** attempt)
        attempt += 1
        await sleep(delay, controller.signal)
      }
    })()
    return () => controller.abort()
  }, [key])
  return key && state.key === key ? state : { status: 'connecting' }
}

/** A session's latest progress note, read again whenever presence reports a change. */
export function useSessionProgress(id: string, updatedAt: string, enabled = true) {
  const selection = useSelection()
  return useQuery({
    queryKey: ['tasks', 'progress', selection, id, updatedAt],
    queryFn: ({ signal }) => post('/api/tasks/get', { selection, input: { id } }, sessionRecord, signal),
    select: (record) => record.progress,
    enabled: enabled && !!selection,
    retry: false,
    staleTime: Infinity,
  })
}
