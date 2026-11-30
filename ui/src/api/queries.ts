import { keepPreviousData, queryOptions, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { get, post } from './client'
import * as s from './schemas'
import { useProject } from '@/app/project'

/*
 * React Query hooks over the daemon API. Every project-scoped call sends the selection of the
 * project chosen in the header switcher.
 */

export const capabilitiesQuery = queryOptions({
  queryKey: ['capabilities'],
  queryFn: ({ signal }) => get('/api/capabilities', s.capabilities, signal),
  staleTime: Infinity,
})

export const sessionQuery = queryOptions({
  queryKey: ['auth', 'session'],
  queryFn: ({ signal }) => get('/auth/session', s.authSession, signal),
  staleTime: 5 * 60_000,
})

export const projectsQuery = queryOptions({
  queryKey: ['projects'],
  queryFn: ({ signal }) => get('/api/projects', s.projectsPage, signal),
  staleTime: 60_000,
})

export function useCapabilities() {
  return useQuery(capabilitiesQuery)
}

export function useSelection(): s.Selection | undefined {
  const project = useProject()
  if (!project) return undefined
  return { project_dir: project.dir ?? undefined, project_id: project.id, project_version: project.version ?? undefined }
}

export function useNowSnapshot() {
  const selection = useSelection()
  return useQuery({
    queryKey: ['now', selection],
    queryFn: ({ signal }) => post('/api/now/web/snapshot', { selection }, s.nowSnapshot, signal),
    enabled: !!selection?.project_dir,
    refetchInterval: 15_000,
  })
}

export function useSessionHeads() {
  const selection = useSelection()
  return useQuery({
    queryKey: ['tasks', 'session-heads', selection],
    queryFn: ({ signal }) => post('/api/tasks/session-heads', { selection }, s.sessionHeads, signal),
    enabled: !!selection,
  })
}

export type CatalogueInput = {
  kind?: 'task' | 'session'
  text?: string
  status?: s.TaskStatus
  flagged?: boolean
  blocked?: boolean
  session_id?: string
  limit?: number
}

export function useCatalogue(input: CatalogueInput, enabled = true) {
  const selection = useSelection()
  return useQuery({
    queryKey: ['tasks', 'catalogue', selection, input],
    queryFn: ({ signal }) => post('/api/tasks/catalogue', { selection, input }, s.cataloguePage, signal),
    enabled: !!selection && enabled,
    placeholderData: keepPreviousData,
  })
}

export function useTaskRecord(id: string | undefined) {
  const selection = useSelection()
  return useQuery({
    queryKey: ['tasks', 'get', selection, id],
    queryFn: ({ signal }) => post('/api/tasks/get', { selection, input: { id, history: true, comments: true } }, s.taskRecord, signal),
    enabled: !!selection && !!id,
  })
}

export function useSessionRecord(id: string | undefined) {
  const selection = useSelection()
  return useQuery({
    queryKey: ['tasks', 'get', selection, id],
    queryFn: ({ signal }) => post('/api/tasks/get', { selection, input: { id, history: true } }, s.sessionRecord, signal),
    enabled: !!selection && !!id,
  })
}

/** PROPOSED endpoint: change status or flag on a task. */
export function useSaveTask() {
  const selection = useSelection()
  const client = useQueryClient()
  return useMutation({
    mutationFn: (input: { id: string; status?: s.TaskStatus; flagged?: boolean }) =>
      post('/api/tasks/save', { selection, input }, s.saveResult),
    onSettled: () => client.invalidateQueries({ queryKey: ['tasks'] }).then(() => client.invalidateQueries({ queryKey: ['now'] })),
  })
}

/** PROPOSED endpoint: leave a note (or a progress update) on a task or session. */
export function useAddNote() {
  const selection = useSelection()
  const client = useQueryClient()
  return useMutation({
    mutationFn: (input: { id: string; body: string; kind?: s.CommentKind | 'progress'; next_step?: string }) =>
      post('/api/tasks/note', { selection, input }, s.noteResult),
    onSettled: () => client.invalidateQueries({ queryKey: ['tasks'] }),
  })
}

export type SearchSettings = { mode: s.SearchMode; k: number; metric: 'cosine' | 'l2' | 'dot'; rerank: boolean }
export const DEFAULT_SEARCH: SearchSettings = { mode: 'hybrid', k: 20, metric: 'cosine', rerank: false }

export function useAstSearch(query: string, settings: SearchSettings) {
  const selection = useSelection()
  const trimmed = query.trim()
  return useQuery({
    queryKey: ['ast', 'search', selection, trimmed, settings],
    queryFn: ({ signal }) =>
      post(
        '/api/ast/search',
        {
          selection,
          search: {
            query: trimmed,
            mode: settings.mode,
            k: settings.k,
            ...(settings.mode === 'fts' ? {} : { metric: settings.metric }),
            rerank: settings.rerank,
          },
        },
        s.astSearch,
        signal,
      ),
    enabled: !!selection && trimmed.length > 0,
    placeholderData: keepPreviousData,
  })
}

/** Selection for graph endpoints, which accept only project_dir and project_version. */
function useGraphSelection() {
  const selection = useSelection()
  return selection ? { project_dir: selection.project_dir, project_version: selection.project_version } : undefined
}

export function useAstSource(entity: s.Entity | undefined) {
  const selection = useSelection()
  return useQuery({
    queryKey: ['ast', 'source', selection, entity?.path],
    queryFn: ({ signal }) => post('/api/ast/source', { selection, source: { path: entity!.path } }, s.astSource, signal),
    enabled: !!selection && !!entity,
  })
}

export function useNeighborhood(entity: s.Entity | undefined) {
  const selection = useGraphSelection()
  return useQuery({
    queryKey: ['ast', 'neighborhood', selection, entity?.entity_key],
    queryFn: ({ signal }) =>
      post(
        '/api/ast/neighborhood',
        {
          selection,
          neighborhood: {
            anchor_label: entity!.kind,
            anchor_key: { type: 'string', value: entity!.entity_key },
            relationship: 'CALLS',
            limit: 200,
          },
        },
        s.neighborhood,
        signal,
      ),
    enabled: !!selection && !!entity,
  })
}

/** Impact = everything that reaches the symbol within two CALLS hops (as the old explorer did). */
export function useImpact(entity: s.Entity | undefined) {
  const selection = useGraphSelection()
  return useQuery({
    queryKey: ['ast', 'impact', selection, entity?.entity_key],
    queryFn: ({ signal }) =>
      post(
        '/api/ast/query',
        {
          selection,
          query: {
            query: `MATCH (n:${entity!.kind})-[:CALLS*1..2]->(anchor:${entity!.kind}) WHERE anchor.entity_key = $anchor_key RETURN DISTINCT n LIMIT 100`,
            parameters: { anchor_key: entity!.entity_key },
          },
        },
        s.queryResult,
        signal,
      ),
    enabled: !!selection && !!entity,
  })
}

export function useCypher() {
  const selection = useGraphSelection()
  return useMutation({
    mutationFn: (query: string) => post('/api/ast/query', { selection, query: { query } }, s.queryResult),
  })
}
