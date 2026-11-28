import { api } from './client'

/** One registered local project checkout, as served by `GET /api/projects`. */
export interface Project { id: string; name: string; dir: string; version: string; current: boolean; index_state: string }

export const projectsApi = {
  list: () => api.get<{ items: Project[] }>('/api/projects').then(page => page.items),
}
