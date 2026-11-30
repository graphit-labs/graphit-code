import { useSyncExternalStore } from 'react'
import type { ActorInfo } from './schemas'

/*
 * Actor names arrive next to the data that mentions them (`actors` in a reply). Every reply
 * adds what it knows here, so any screen can name an actor id it has seen.
 */
const known = new Map<string, ActorInfo>()
const listeners = new Set<() => void>()
let version = 0

export function rememberActors(actors: unknown) {
  if (!actors || typeof actors !== 'object') return
  let changed = false
  for (const [id, info] of Object.entries(actors as Record<string, ActorInfo>)) {
    const previous = known.get(id)
    if (info && typeof info.name === 'string' && (previous?.name !== info.name || previous?.kind !== info.kind)) {
      known.set(id, info)
      changed = true
    }
  }
  if (changed) {
    version += 1
    listeners.forEach((listener) => listener())
  }
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export function useActor(id: string | null | undefined): ActorInfo | undefined {
  useSyncExternalStore(subscribe, () => version)
  return id ? known.get(id) : undefined
}

export function actorName(id: string): string | undefined {
  return known.get(id)?.name
}
