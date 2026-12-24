import { keepPreviousData, queryOptions, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { ApiError, get, post, send } from './client'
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
  // The daemon's provider can change while the app is open (a Broker added or removed).
  refetchOnWindowFocus: 'always',
})

export const sessionQuery = queryOptions({
  queryKey: ['auth', 'session'],
  queryFn: ({ signal }) => get('/auth/session', s.authSession, signal),
  staleTime: 5 * 60_000,
  // Signed out is an answer, not a failure: the sign-in page shows at once.
  retry: (count, error) => !(error instanceof ApiError && error.status === 401) && count < 3,
})

/** The signed-in person's AI credentials; only Broker accounts have them. */
export function useAiKeys(enabled = true) {
  const broker = useCapabilities().data?.mode === 'broker'
  return useQuery({ queryKey: ['ai-keys'], queryFn: ({ signal }) => get('/api/ai-keys', s.aiKeys, signal), enabled: broker && enabled })
}

export function useAiKeyActions() {
  const client = useQueryClient()
  const onSuccess = (keys: s.AiKeys) => {
    client.setQueryData(['ai-keys'], keys)
    // The models on offer depend on the credential.
    void client.invalidateQueries({ queryKey: ['live', 'catalog'] })
  }
  return {
    save: useMutation({ mutationFn: ({ provider, kind, key }: { provider: string; kind: s.CredentialKind; key: string }) => send('PUT', `/api/ai-keys/${provider}`, { kind, key }, s.aiKeys), onSuccess }),
    remove: useMutation({ mutationFn: (provider: string) => send('DELETE', `/api/ai-keys/${provider}`, {}, s.aiKeys), onSuccess }),
  }
}

/** Local mode lists the daemon's projects; Broker mode, the projects the account may read. */
export function projectsQuery(mode: s.Capabilities['mode'] | undefined) {
  return queryOptions({
    queryKey: ['projects', mode],
    enabled: !!mode,
    staleTime: 60_000,
    queryFn: async ({ signal }): Promise<s.Project[]> => {
      if (mode === 'local') return (await get('/api/projects', s.projectsPage, signal)).items
      const page = await post('/api/tasks/contexts', { selection: {} }, s.contextsPage, signal)
      const names = new Map((page.projects ?? []).map((p) => [p.project_id, p.name]))
      return page.contexts.map((context) => ({
        id: context.project_id ?? '',
        name: names.get(context.project_id ?? '') ?? context.project_dir?.split(/[\\/]/).pop() ?? '',
        dir: context.project_dir ?? null,
        version: context.project_version ?? null,
        current: context.project_id === page.current?.project_id && context.project_version === page.current?.project_version,
        index_state: 'ready' as const,
      }))
    },
  })
}

export function useCapabilities() {
  return useQuery(capabilitiesQuery)
}

export function useFeature(feature: keyof s.Capabilities['features']): boolean {
  return useCapabilities().data?.features[feature] ?? false
}

export function useSelection(): s.Selection | undefined {
  const project = useProject()
  if (!project) return undefined
  return { project_dir: project.dir ?? undefined, project_id: project.id, project_version: project.version ?? undefined }
}

/** Selection for graph endpoints, which accept only project_dir and project_version. */
function useGraphSelection() {
  const selection = useSelection()
  return selection?.project_dir && selection.project_version
    ? { project_dir: selection.project_dir, project_version: selection.project_version }
    : undefined
}

// ── Status ──────────────────────────────────────────────────────────────────

export function useStatus() {
  const enabled = useFeature('status')
  return useQuery({
    queryKey: ['status'],
    queryFn: ({ signal }) => get('/api/status', s.status, signal),
    enabled,
    refetchInterval: 10_000,
  })
}

export function useDaemonStatus() {
  return useQuery({
    queryKey: ['daemon'],
    queryFn: ({ signal }) => get('/api/daemon/status', s.daemonStatus, signal),
    refetchInterval: 10_000,
  })
}

export function useIndexStatus(project: s.Project | undefined) {
  const enabled = useFeature('status')
  const selection = project && { project_dir: project.dir ?? undefined, project_id: project.id, project_version: project.version ?? undefined }
  return useQuery({
    queryKey: ['index', selection],
    queryFn: ({ signal }) => post('/api/index/status', { selection, input: {} }, s.indexStatus, signal),
    enabled: enabled && !!project?.dir,
    refetchInterval: (query) => (query.state.data?.observation.running ? 2_000 : 15_000),
  })
}

export function useRunIndex() {
  const client = useQueryClient()
  return useMutation({
    mutationFn: (project: s.Project) =>
      post(
        '/api/index/run',
        { selection: { project_dir: project.dir ?? undefined, project_id: project.id, project_version: project.version ?? undefined }, input: {} },
        s.indexStatus,
      ),
    onSettled: () => Promise.all([client.invalidateQueries({ queryKey: ['index'] }), client.invalidateQueries({ queryKey: ['projects'] })]),
  })
}

export function useDreamStatus() {
  const selection = useSelection()
  const enabled = useFeature('dream')
  return useQuery({
    queryKey: ['dream', selection],
    queryFn: ({ signal }) => post('/api/dream/status', { selection }, s.dreamStatus, signal),
    enabled: enabled && !!selection,
  })
}

// ── Now and Work ────────────────────────────────────────────────────────────

export function useNowSnapshot() {
  const selection = useSelection()
  const mode = useCapabilities().data?.mode
  return useQuery({
    queryKey: ['now', mode, selection],
    queryFn: ({ signal }) =>
      mode === 'broker' ? brokerNow(selection!, signal) : post('/api/now/web/snapshot', { selection }, s.nowSnapshot, signal),
    enabled: !!mode && !!selection?.project_dir,
    refetchInterval: 15_000,
  })
}

/**
 * Broker accounts have no project snapshot route; the same sections are read from the task,
 * memory and docs reads the account is allowed. A failed read fails only its section.
 */
async function brokerNow(selection: s.Selection, signal: AbortSignal): Promise<s.NowSnapshot> {
  type Sections = s.NowSnapshot['snapshot']['sections']
  const ns = (ms: number) => `${ms}000000`
  const section = <T,>(result: PromiseSettledResult<T[]>) =>
    result.status === 'fulfilled'
      ? { availability: 'available' as const, items: result.value.slice(0, 20), total: result.value.length, has_more: result.value.length > 20, error: null }
      : { availability: 'failed' as const, items: [], total: null, has_more: null, error: 'unavailable' as const }
  const [sessions, tasks, memories, docs] = await Promise.allSettled([
    post('/api/tasks/session-heads', { selection }, s.sessionHeads, signal).then((page) =>
      page.items
        .filter((h) => h.status === 'in_progress')
        .map((h) => ({
          id: h.id,
          title: h.title,
          owner: h.owner ?? '',
          updated_at: ns(h.updated_at),
          completed_tasks: h.completed_tasks,
          total_tasks: h.total_tasks,
          progress_summary: h.progress_summary,
          next_step: h.next_step,
        })),
    ),
    post('/api/tasks/catalogue', { selection, input: { kind: 'task', status: 'in_progress', limit: 20 } }, s.cataloguePage, signal).then((page) =>
      page.items.flatMap((i) => (i.kind === 'task' ? [{ id: i.id, session_id: i.session_id, title: i.title, owner: i.owner ?? '', updated_at: ns(i.updated_at) }] : [])),
    ),
    post('/api/memory/list', { selection, input: {} }, s.memoryList, signal).then((list) =>
      [...(list.native.memories ?? [])]
        .sort((a, b) => b.updated_at - a.updated_at)
        .map((m) => ({ id: m.id, title: m.title, updated_by: m.updated_by, updated_at: ns(m.updated_at) })),
    ),
    post('/api/knowledge/heads', { selection, input: {} }, s.knowledgeHeads, signal).then((heads) =>
      (heads.native.heads ?? []).map((h) => ({ slug: h.slug, title: h.title, updated_at: h.updated_at })),
    ),
  ])
  const sections: Sections = { sessions: section(sessions), tasks: section(tasks), memories: section(memories), knowledge: section(docs) }
  return { selection, snapshot: { project_id: selection.project_id ?? '', generated_at: ns(Date.now()), sections } }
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

function useInvalidateWork() {
  const client = useQueryClient()
  return () => Promise.all([client.invalidateQueries({ queryKey: ['tasks'] }), client.invalidateQueries({ queryKey: ['now'] })])
}

/** Change status or flag on a task or session (graphit_task_save on an existing record). */
export function useSaveTask() {
  const selection = useSelection()
  const invalidate = useInvalidateWork()
  return useMutation({
    mutationFn: (input: { id: string; status?: s.TaskStatus; flagged?: boolean }) => post('/api/tasks/save', { selection, input }, s.saveResult),
    onSettled: invalidate,
  })
}

/** Leave a note or a progress update on a task or session (graphit_task_note). */
export function useAddNote() {
  const selection = useSelection()
  const invalidate = useInvalidateWork()
  return useMutation({
    mutationFn: (input: { id: string; body: string; kind?: s.CommentKind | 'progress'; next_step?: string }) =>
      post('/api/tasks/note', { selection, input }, s.noteResult),
    onSettled: invalidate,
  })
}

// ── Code ────────────────────────────────────────────────────────────────────

/** `rerank: 'config'` leaves the choice to the `search.rerank` setting. */
export type SearchSettings = { mode: s.SearchMode; k: number; metric: 'cosine' | 'l2' | 'dot'; rerank: 'config' | 'on' | 'off' }
export const DEFAULT_SEARCH: SearchSettings = { mode: 'hybrid', k: 20, metric: 'cosine', rerank: 'config' }

export function useAstSearch(query: string, settings: SearchSettings) {
  // Broker graph routes take only the directory and version; local ones accept them too.
  const selection = useGraphSelection()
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
            ...(settings.rerank === 'config' ? {} : { rerank: settings.rerank === 'on' }),
          },
        },
        s.astSearch,
        signal,
      ),
    enabled: !!selection && trimmed.length > 0,
    placeholderData: keepPreviousData,
  })
}

/** One symbol by its entity key: the direct link to a symbol. */
export function useSymbol(entityKey: string | undefined, kind?: string) {
  const selection = useGraphSelection()
  return useQuery({
    queryKey: ['ast', 'symbol', selection, entityKey, kind],
    queryFn: ({ signal }) => post('/api/ast/symbol', { selection, entity_key: entityKey, kind }, s.symbol, signal),
    enabled: !!selection && !!entityKey,
    select: (data) => data.entity,
  })
}

export function useAstSource(entity: { path: string } | undefined) {
  const selection = useGraphSelection()
  return useQuery({
    queryKey: ['ast', 'source', selection, entity?.path],
    queryFn: ({ signal }) => post('/api/ast/source', { selection, source: { path: entity!.path } }, s.astSource, signal),
    enabled: !!selection && !!entity,
  })
}

/** What reaches the symbol (incoming) or what it reaches (outgoing) within `depth` hops. */
export function useReach(entityKey: string | undefined, kind: string | undefined, direction: 'incoming' | 'outgoing', depth: number) {
  const selection = useGraphSelection()
  return useQuery({
    queryKey: ['ast', 'impact', selection, entityKey, kind, direction, depth],
    queryFn: ({ signal }) => post('/api/ast/impact', { selection, entity_key: entityKey, kind, direction, depth }, s.impact, signal),
    enabled: !!selection && !!entityKey,
  })
}

export function useCypher() {
  const selection = useGraphSelection()
  return useMutation({
    mutationFn: (query: string) => post('/api/ast/query', { selection, query: { query } }, s.queryResult),
  })
}

// ── Memory ──────────────────────────────────────────────────────────────────

export type MemoryScope = 'project' | 'user'
export type MemoryFilter = { classification?: s.MemoryClass; tag?: string; mandatory?: boolean; important?: boolean }

function memoryBase(scope: MemoryScope) {
  return scope === 'user' ? '/api/user-memory' : '/api/memory'
}

/** Project memory sends the project selection; personal memory belongs to the user, not a project. */
function useMemoryBody(scope: MemoryScope) {
  const selection = useSelection()
  return {
    ready: scope === 'user' || !!selection,
    body: (input: unknown) => (scope === 'user' ? { input } : { selection, input }),
    key: scope === 'user' ? 'user' : selection,
  }
}

function clean<T extends object>(value: T): T {
  return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined && v !== '')) as T
}

export function useMemories(scope: MemoryScope, filter: MemoryFilter, text: string) {
  const { ready, body, key } = useMemoryBody(scope)
  const trimmed = text.trim()
  const semantic = useFeature('semantic_search')
  return useQuery({
    queryKey: ['memory', scope, key, filter, trimmed],
    queryFn: async ({ signal }) => {
      if (!trimmed) {
        const list = await post(`${memoryBase(scope)}/list`, body(clean(filter)), s.memoryList, signal)
        return { state: list.native.state, items: list.native.memories ?? [] }
      }
      const found = await post(
        `${memoryBase(scope)}/search`,
        body({ text: trimmed, top_k: 50, mode: semantic ? 'hybrid' : 'fts', filter: clean(filter) }),
        s.memorySearch,
        signal,
      )
      const items = (found.native.hits ?? []).filter((hit) => !hit.deleted).map((hit) => hit.current ?? hit.matched)
      return { state: found.native.state, items }
    },
    enabled: ready,
    placeholderData: keepPreviousData,
  })
}

export function useMemory(scope: MemoryScope, id: string | undefined) {
  const { ready, body, key } = useMemoryBody(scope)
  return useQuery({
    queryKey: ['memory', scope, key, 'get', id],
    queryFn: ({ signal }) => post(`${memoryBase(scope)}/get`, body({ id }), s.memoryGet, signal),
    enabled: ready && !!id,
    select: (data) => data.native.memory ?? null,
  })
}

export function useMemoryHistory(scope: MemoryScope, id: string | undefined) {
  const { ready, body, key } = useMemoryBody(scope)
  return useQuery({
    queryKey: ['memory', scope, key, 'history', id],
    queryFn: ({ signal }) => post(`${memoryBase(scope)}/history`, body({ id }), s.memoryHistory, signal),
    enabled: ready && !!id,
    select: (data) => data.native,
  })
}

export type MemoryDraft = {
  title: string
  body: string
  classification?: s.MemoryClass
  mandatory: boolean
  important: boolean
  tags: string[]
}

export function useMemoryWrite(scope: MemoryScope) {
  const { body } = useMemoryBody(scope)
  const client = useQueryClient()
  const invalidate = () => Promise.all([client.invalidateQueries({ queryKey: ['memory', scope] }), client.invalidateQueries({ queryKey: ['now'] })])
  const base = memoryBase(scope)
  return {
    create: useMutation({
      mutationFn: (draft: MemoryDraft) => post(`${base}/create`, body({ ...clean(draft), references: [] }), s.memoryWrite),
      onSettled: invalidate,
    }),
    update: useMutation({
      mutationFn: ({ id, ...draft }: MemoryDraft & { id: string }) => post(`${base}/update`, body({ id, ...clean(draft) }), s.memoryWrite),
      onSettled: invalidate,
    }),
    remove: useMutation({
      mutationFn: (id: string) => post(`${base}/delete`, body({ id }), s.memoryWrite),
      onSettled: invalidate,
    }),
  }
}

// ── Docs (Knowledge) ────────────────────────────────────────────────────────

export function useDocHeads() {
  const selection = useSelection()
  return useQuery({
    queryKey: ['docs', 'heads', selection],
    queryFn: ({ signal }) => post('/api/knowledge/heads', { selection, input: {} }, s.knowledgeHeads, signal),
    enabled: !!selection,
    select: (data) => ({ state: data.native.state, heads: data.native.heads ?? [] }),
  })
}

export function useDocPage(slug: string | undefined) {
  const selection = useSelection()
  return useQuery({
    queryKey: ['docs', 'page', selection, slug],
    queryFn: ({ signal }) => post('/api/knowledge/page', { selection, input: { slug } }, s.knowledgePage, signal),
    enabled: !!selection && !!slug,
    select: (data) => data.native.page,
  })
}

export function useDocSearch(text: string) {
  const selection = useSelection()
  const trimmed = text.trim()
  const semantic = useFeature('semantic_search')
  return useQuery({
    queryKey: ['docs', 'search', selection, trimmed, semantic],
    queryFn: ({ signal }) =>
      post(
        '/api/knowledge/search',
        { selection, input: { query: trimmed, mode: semantic ? 'hybrid' : 'fts', page_size: 20, preview: true } },
        s.knowledgeSearch,
        signal,
      ),
    enabled: !!selection && trimmed.length > 0,
    placeholderData: keepPreviousData,
    select: (data) => data.native.hits ?? [],
  })
}

/** Docs health (missing metadata, broken links, orphans, stale pages); local daemons only. */
export function useDocLint() {
  const selection = useSelection()
  const local = useCapabilities().data?.mode === 'local'
  return useQuery({
    queryKey: ['docs', 'lint', selection],
    queryFn: ({ signal }) => post('/api/knowledge/lint', { selection }, s.knowledgeLint, signal),
    enabled: local && !!selection,
  })
}

// ── Live search ─────────────────────────────────────────────────────────────

export function useLiveAgents() {
  const local = useCapabilities().data?.mode === 'local'
  const live = useFeature('live')
  return useQuery({
    queryKey: ['live', 'agents'],
    queryFn: ({ signal }) => get('/api/live/agents', s.liveAgents, signal),
    enabled: local && live,
    select: (data) => data.agents,
  })
}

/** Broker mode: the installed contexts and agents a session may use. */
export function useLiveCatalog() {
  const broker = useCapabilities().data?.mode === 'broker'
  const live = useFeature('live')
  return useQuery({
    queryKey: ['live', 'catalog'],
    queryFn: ({ signal }) => get('/api/live/artifacts', s.liveCatalog, signal),
    enabled: broker && live,
  })
}

export function useLiveSessions() {
  const enabled = useFeature('live')
  return useQuery({
    queryKey: ['live', 'sessions'],
    queryFn: ({ signal }) => get('/api/live/sessions', s.liveSessions, signal),
    enabled,
    select: (data) => data.sessions,
  })
}

export type LiveCreate =
  | {
      mode: 'local'
      request_id: string
      sources: Array<{ project_id: string; project_version: string }>
      /** Hub contexts to read too: installed here, or published and read without installing. */
      contexts?: s.LiveSelection[]
      binding: string
      model: string
      title?: string
      prompt: string
    }
  | {
      mode: 'broker'
      request_id: string
      project: { project_id: string; project_version: string }
      binding: string
      agent: s.LiveSelection
      artifacts: s.LiveSelection[]
      model: string
      title?: string
      prompt: string
    }

export function useLiveActions() {
  const client = useQueryClient()
  const invalidate = () => client.invalidateQueries({ queryKey: ['live', 'sessions'] })
  const session = (path: string, body: unknown) => post(path, body, s.liveSession)
  return {
    create: useMutation({
      mutationFn: ({ mode: _mode, ...body }: LiveCreate) => session('/api/live/sessions', body),
      onSettled: invalidate,
    }),
    send: useMutation({
      mutationFn: ({ id, text }: { id: string; text: string }) =>
        session(`/api/live/sessions/${encodeURIComponent(id)}/messages`, { turn_id: crypto.randomUUID(), text }),
      onSettled: invalidate,
    }),
    cancel: useMutation({
      mutationFn: (id: string) => session(`/api/live/sessions/${encodeURIComponent(id)}/cancel`, {}),
      onSettled: invalidate,
    }),
    close: useMutation({
      mutationFn: (id: string) => session(`/api/live/sessions/${encodeURIComponent(id)}/close`, {}),
      onSettled: invalidate,
    }),
  }
}

// ── Answers ─────────────────────────────────────────────────────────────────

export type AnswerScope = s.AnswerScopeName

function answerBase(scope: AnswerScope) {
  return scope === 'user' ? '/api/user-answers' : '/api/answers'
}

/**
 * Personal Answers belong to the user, not a project; shared ones to the selected project
 * version. Share, unshare and the share listing touch both, so they always send the selection.
 */
function useAnswerBody(scope: AnswerScope) {
  const selection = useSelection()
  const enabled = useFeature('answers')
  return {
    ready: enabled && (scope === 'user' || !!selection),
    body: (input: unknown, both = false) => (scope === 'user' && !both ? { input } : { selection, input }),
    key: scope === 'user' ? 'user' : selection,
    selection,
  }
}

/** What the Answers list shows of an Answer, from a list page or a search hit. */
export type AnswerItem = Pick<s.AnswerSummary, 'id' | 'revision' | 'title' | 'question' | 'shared_from' | 'updated_by' | 'updated_at'> & {
  turn_count?: number
  origin?: s.AnswerOrigin
  snippet?: string
}

/** One page of Answers, newest first, or the best matches for `text`. */
export function useAnswers(scope: AnswerScope, text: string, enabled = true) {
  const { ready, body, key } = useAnswerBody(scope)
  const trimmed = text.trim()
  const semantic = useFeature('semantic_search')
  return useQuery({
    queryKey: ['answers', scope, key, 'list', trimmed],
    queryFn: async ({ signal }): Promise<{ items: AnswerItem[]; total: number }> => {
      if (!trimmed) {
        const list = await post(`${answerBase(scope)}/list`, body({ limit: 100 }), s.answerList, signal)
        return { items: list.answers, total: list.total }
      }
      const found = await post(`${answerBase(scope)}/search`, body({ text: trimmed, mode: semantic ? 'hybrid' : 'fts', limit: 50 }), s.answerSearch, signal)
      return { items: found.hits, total: found.total }
    },
    enabled: ready && enabled,
    placeholderData: keepPreviousData,
  })
}

/** One Answer with its thread: the question, every refinement, edit, share and unshare. */
export function useAnswer(scope: AnswerScope, id: string | undefined) {
  const { ready, body, key } = useAnswerBody(scope)
  return useQuery({
    queryKey: ['answers', scope, key, 'get', id],
    queryFn: ({ signal }) => post(`${answerBase(scope)}/get`, body({ id, thread: true }), s.answerDetail, signal),
    enabled: ready && !!id,
  })
}

/** Every revision with its author and document, including a deleted (or shared away) Answer's. */
export function useAnswerHistory(scope: AnswerScope, id: string | undefined, enabled = true) {
  const { ready, body, key } = useAnswerBody(scope)
  return useQuery({
    queryKey: ['answers', scope, key, 'history', id],
    queryFn: ({ signal }) => post(`${answerBase(scope)}/history`, body({ id }), s.answerHistory, signal),
    enabled: ready && !!id && enabled,
  })
}

/**
 * The ids of the caller's Answers that are shared into a project: only their sharer may unshare
 * them. Paged by the server; read until every shared one is known.
 */
export function useSharedByMe(enabled = true) {
  const { ready, body, key } = useAnswerBody('user')
  return useQuery({
    queryKey: ['answers', 'user', key, 'shared-by-me'],
    queryFn: async ({ signal }) => {
      const ids = new Set<string>()
      for (let offset = 0, page = 0; page < 10; page++) {
        const shares = await post('/api/user-answers/shares', body({ state: 'shared', limit: 100, offset }, true), s.answerShares, signal)
        shares.mine.forEach((item) => ids.add(item.answer.id))
        offset += shares.mine.length
        if (shares.mine.length === 0 || offset >= shares.mine_total) break
      }
      return ids
    },
    enabled: ready && enabled,
  })
}

/** Share (personal → project), unshare (project → its sharer) and delete. */
export function useAnswerActions(scope: AnswerScope) {
  const { body } = useAnswerBody(scope)
  const client = useQueryClient()
  const invalidate = () => client.invalidateQueries({ queryKey: ['answers'] })
  const base = answerBase(scope)
  const change = (operation: string, both = false) => (input: { id: string; revision: number }) =>
    post(`${base}/${operation}`, body({ id: input.id, revision: input.revision }, both), s.answerWritten)
  return {
    share: useMutation({ mutationFn: change('share', true), onSettled: invalidate }),
    unshare: useMutation({ mutationFn: change('unshare', true), onSettled: invalidate }),
    remove: useMutation({ mutationFn: change('delete'), onSettled: invalidate }),
  }
}

export type RefineRequest = {
  id: string
  scope: AnswerScope
  revision: number
  intent: s.RefineIntent
  instruction: string
  quote?: s.AnswerQuote
}

/** Start a refinement; its progress streams from `/api/answers/refine/{turn_id}/events`. */
export function useRefine() {
  const selection = useSelection()
  return useMutation({
    mutationFn: (request: RefineRequest) =>
      post('/api/answers/refine', { selection, input: { ...request, turn_id: crypto.randomUUID() } }, s.refineStatus),
  })
}

// ── Unified search ──────────────────────────────────────────────────────────

export type UnifiedSearchInput = {
  text: string
  mode: 'fts' | 'semantic' | 'hybrid'
  kinds: s.SearchKind[]
  scope: 'all' | 'project' | 'user'
  since?: string
  until?: string
  sort: 'relevance' | 'recent' | 'timeline'
  period?: s.SearchPeriod
}

/** Every module at once: tasks, sessions, memories, Answers, docs and code (POST /api/search). */
export function useUnifiedSearch(input: UnifiedSearchInput) {
  const selection = useSelection()
  const text = input.text.trim()
  const project = selection?.project_dir ?? selection?.project_id
  return useQuery({
    queryKey: ['search', project, { ...input, text }],
    queryFn: ({ signal }) =>
      post(
        '/api/search',
        {
          text,
          mode: input.mode,
          ...(input.kinds.length ? { kinds: input.kinds } : {}),
          scope: input.scope,
          ...(input.since ? { since: input.since } : {}),
          ...(input.until ? { until: input.until } : {}),
          sort: input.sort,
          ...(input.sort === 'timeline' && input.period ? { period: input.period } : {}),
          limit: 50,
          ...(project ? { project } : {}),
        },
        s.unifiedSearch,
        signal,
      ),
    enabled: !!selection && text.length > 0,
    placeholderData: keepPreviousData,
  })
}
