import { useMemo, useState } from 'react'
import { useInstalledFiles, useInstalledLibraries, useProjectScope, type Listing } from '@/api/hub'
import { NATIVE_BINDINGS, type NativeBinding } from '@/api/schemas'
import type { TFunction } from 'i18next'
import { ApiError } from '@/api/client'
import { errorMessage } from '@/lib/errors'
import { storage, store } from '@/lib/utils'

/* Hub helpers shared by its views. */

/** The file most artifacts of a kind are written around; the reader can type any other path. */
export function mainFile(kind: string, id: string): string {
  const base = id.split('/').pop() ?? id
  return kind === 'skill' ? 'SKILL.md' : kind === 'mcp' ? 'mcp.json' : `${base}.md`
}

const BINDING_KEY = 'graphit.hub.binding'

/** The agent installs are written for, remembered between visits. */
export function useBinding() {
  const [binding, setBinding] = useState<NativeBinding>(() => {
    const saved = storage(BINDING_KEY) as NativeBinding | null
    return saved && NATIVE_BINDINGS.includes(saved) ? saved : 'claude'
  })
  return [
    binding,
    (value: NativeBinding) => {
      store(BINDING_KEY, value)
      setBinding(value)
    },
  ] as const
}

/** One Hub release to search with Live. With `provider` and `producer` it is read where it is published. */
export type LiveRelease = { kind: string; id: string; version: string; provider?: string | null; producer?: string | null }

/**
 * Live search's handoff for a release: `/live?hub=<kind>:<id>@<version>`, plus the provider and
 * producer that publish it, so Live can read it whether or not it is installed here.
 */
export function liveHref({ kind, id, version, provider, producer }: LiveRelease): string {
  const params = new URLSearchParams({ hub: `${kind}:${id}@${version}` })
  if (provider && producer) {
    params.set('provider', provider)
    params.set('producer', producer)
  }
  return `/live?${params.toString()}`
}

/** What this project and this machine already have, to mark results and offer Update. */
export type Installed = ReturnType<typeof useInstalled>

export function useInstalled() {
  const scope = useProjectScope()
  const files = useInstalledFiles(scope)
  const libraries = useInstalledLibraries()
  return useMemo(() => {
    const same = (l: { producer: string; artifact_type: string; id: string }) => (e: { producer: string; artifact_type: string; id: string }) =>
      e.producer === l.producer && e.artifact_type === l.artifact_type && e.id === l.id
    return {
      files: (l: Listing) => (files.data?.entries ?? []).filter(same(l)),
      library: (l: Listing) => (libraries.data?.entries ?? []).find(same(l)),
      has: (l: Listing) => (files.data?.entries ?? []).some(same(l)) || (libraries.data?.entries ?? []).some(same(l)),
    }
  }, [files.data, libraries.data])
}

/**
 * Publishing and unpublishing from the web need the daemon's owner to name the account a Hub
 * administrator; a refusal says so instead of a bare "no permission".
 */
export function publishError(error: unknown, t: TFunction): string {
  return error instanceof ApiError && error.status === 403 ? t('hub.share.notAdmin') : errorMessage(error, t)
}

/** The app's scrolling area keeps its offset across Hub views; a new view starts at its top. */
export function scrollMainToTop() {
  document.getElementById('main')?.scrollTo?.({ top: 0 })
}
