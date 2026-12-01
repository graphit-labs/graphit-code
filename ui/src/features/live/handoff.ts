import type { LiveSelection } from '@/api/schemas'

/**
 * The Hub's `?hub=<type>:<id>@<version>` handoff. With `&provider=<provider>&producer=<project id>`
 * it names a release published on that Broker provider, read without installing it.
 */
export function handoff(params: URLSearchParams): LiveSelection | undefined {
  const match = /^([^:]+):([^@]+)@(.+)$/.exec(params.get('hub') ?? '')
  if (!match) return undefined
  const [, type = '', id = '', version = ''] = match
  const provider = params.get('provider')
  const producer = params.get('producer')
  return provider && producer
    ? { source: 'published', instance_id: provider, project_id: producer, project_kind: null, type, id, version }
    : { source: 'hub', instance_id: null, project_id: null, project_kind: null, type, id, version }
}

/** The same Hub release, whether installed here or published. */
export function sameRelease(a: LiveSelection, b: LiveSelection): boolean {
  return a.type === b.type && a.id === b.id && a.version === b.version
}
