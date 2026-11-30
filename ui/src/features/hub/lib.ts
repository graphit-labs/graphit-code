import { useMemo, useState } from 'react'
import { useInstalledFiles, useInstalledLibraries, useProjectScope, type Listing } from '@/api/hub'
import { NATIVE_BINDINGS, type NativeBinding } from '@/api/schemas'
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
