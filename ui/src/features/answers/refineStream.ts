import { useEffect, useState } from 'react'
import * as s from '@/api/schemas'

export type RefineProgress = {
  /** The job's status: `running`, then `completed` (new revision, reply) or `failed` (error). */
  status?: s.RefineStatus
  /** The agent's steps as Live wire events: state, prompt, text, tools, `refined`, error. */
  events: s.LiveEvent[]
  /** `gone`: the daemon no longer has the job (it restarted or forgot it). */
  problem?: 'gone'
}

/**
 * A refinement's progress (server-sent events): `opened` with its status, one `event` per step
 * and `closed` with the final status. A dropped connection reopens (the browser does it) and the
 * steps already shown are skipped. Mount it once per turn (`key` the component by the turn id).
 */
export function useRefineStream(turnId: string | undefined, initial?: s.RefineStatus): RefineProgress {
  const [state, setState] = useState<RefineProgress>({ status: initial, events: [] })
  useEffect(() => {
    if (!turnId || typeof EventSource === 'undefined') return
    let finished = false
    const seen = new Set<string>()
    const source = new EventSource(`/api/answers/refine/${encodeURIComponent(turnId)}/events`)
    const status = (message: Event) => {
      const parsed = s.refineStatus.safeParse(JSON.parse((message as MessageEvent<string>).data))
      return parsed.success ? parsed.data : undefined
    }
    source.addEventListener('opened', (message) => {
      const opened = status(message)
      if (opened) setState((current) => ({ ...current, status: opened }))
    })
    source.addEventListener('event', (message) => {
      const parsed = s.liveEvent.safeParse(JSON.parse((message as MessageEvent<string>).data))
      if (!parsed.success || seen.has(parsed.data.sequence)) return
      seen.add(parsed.data.sequence)
      setState((current) => ({ ...current, events: [...current.events, parsed.data] }))
    })
    source.addEventListener('closed', (message) => {
      finished = true
      const closed = status(message)
      if (closed) setState((current) => ({ ...current, status: closed }))
      source.close()
    })
    source.addEventListener('error', () => {
      // A refused stream (an unknown job) does not come back; a dropped one reopens by itself.
      if (!finished && source.readyState === EventSource.CLOSED) {
        setState((current) => (!current.status || current.status.state === 'running' ? { ...current, problem: 'gone' } : current))
      }
    })
    return () => source.close()
  }, [turnId])
  return state
}
