import { PROJECT } from './ids'

export const projects = [
  { id: PROJECT.code, name: 'graphit-code', dir: '/home/dev/labs/graphit-code', version: 'simplify', current: true, index_state: 'ready' },
  { id: PROJECT.broker, name: 'graphit-broker', dir: '/home/dev/labs/graphit-broker', version: 'main', current: false, index_state: 'indexing' },
  { id: PROJECT.mobile, name: 'field-app', dir: '/home/dev/work/field-app', version: 'release/2.4', current: false, index_state: 'failed' },
  { id: PROJECT.docs, name: 'docs-site', dir: null, version: null, current: false, index_state: 'offline' },
] as const

export const projectSelection = (id: string) => {
  const p = projects.find((item) => item.id === id) ?? projects[0]
  return { project_dir: p.dir ?? undefined, project_id: p.id, project_version: p.version ?? undefined }
}
