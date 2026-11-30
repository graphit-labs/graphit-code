import { useEffect, useState } from 'react'
import { ApiError, get } from '@/api/client'
import * as s from '@/api/schemas'

export type LiveStream = {
  session?: s.LiveSession
  events: s.LiveEvent[]
  /** `gone`: the daemon no longer has the session (it restarted); `failed`: it could not be read. */
  problem?: 'gone' | 'failed'
}

/**
 * The session's transcript: the stored events first, then new ones as the server sends them
 * (server-sent events). The connection reopens from the last event it saw.
 */
export function useLiveStream(id: string | undefined, attempt: number): LiveStream {
  const [state, setState] = useState<LiveStream>({ events: [] })
  useEffect(() => {
    if (!id) return
    let source: EventSource | undefined
    let stopped = false
    const controller = new AbortController()
    const seen = new Set<string>()
    const add = (events: s.LiveEvent[]) =>
      setState((current) => {
        const fresh = events.filter((e) => !seen.has(e.sequence))
        fresh.forEach((e) => seen.add(e.sequence))
        if (fresh.length === 0) return current
        const last = [...fresh].reverse().find((e) => e.data.type === 'state')
        const session = current.session && last?.data.type === 'state' ? { ...current.session, state: last.data.state } : current.session
        return { ...current, session, events: [...current.events, ...fresh] }
      })
    get(`/api/live/sessions/${encodeURIComponent(id)}`, s.liveReplay, controller.signal)
      .then((replay) => {
        if (stopped) return
        setState({ session: replay.session, events: [] })
        add(replay.events)
        const last = replay.events.at(-1)?.sequence ?? '0'
        const query = new URLSearchParams({ generation: replay.session.cursor.generation, sequence: last })
        if (typeof EventSource === 'undefined') return // Test environments: the stored transcript only.
        source = new EventSource(`/api/live/sessions/${encodeURIComponent(id)}/events?${query}`)
        source.addEventListener('event', (message) => {
          const parsed = s.liveEvent.safeParse(JSON.parse((message as MessageEvent<string>).data))
          if (parsed.success) add([parsed.data])
        })
        source.addEventListener('closed', (message) => {
          const parsed = s.liveSession.safeParse(JSON.parse((message as MessageEvent<string>).data))
          if (parsed.success) setState((current) => ({ ...current, session: parsed.data }))
          source?.close()
        })
      })
      .catch((error: unknown) => {
        if (stopped) return
        setState({ events: [], problem: error instanceof ApiError && error.status === 404 ? 'gone' : 'failed' })
      })
    return () => {
      stopped = true
      controller.abort()
      source?.close()
    }
  }, [id, attempt])
  return state
}
