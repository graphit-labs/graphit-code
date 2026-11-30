import { api } from './client'

/** One registered project, as served by `GET /api/projects`. An offline project has no checkout. */
export interface ProjectRow { id: string; name: string; dir: string | null; version: string | null; current: boolean; index_state: string }
/** A registered project with a local checkout. */
export type Project = ProjectRow & { dir: string; version: string }

export const isCheckout = (row: ProjectRow): row is Project => row.dir !== null && row.version !== null

export const projectsApi = {
  /** Every page of the registry. */
  list: async () => {
    const rows: ProjectRow[] = []
    let cursor: string | undefined
    do {
      const page = await api.get<{ items: ProjectRow[]; cursor?: string }>('/api/projects' + (cursor ? '?cursor=' + encodeURIComponent(cursor) : ''))
      rows.push(...page.items)
      cursor = page.cursor
    } while (cursor)
    return rows
  },
}
