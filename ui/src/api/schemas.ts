import { z } from 'zod'

/*
 * Shapes of the daemon's UI API, validated at the boundary.
 * Paths and fields follow crates/graphit-app (source_server/local_ui.rs, task_protocol/output.rs,
 * graph_server, project_now.rs). Objects are loose: extra fields are tolerated, missing required
 * ones fail. Proposed endpoints (not in the daemon yet) are marked PROPOSED.
 */

export const selection = z.object({
  project_dir: z.string().optional(),
  project_id: z.string().optional(),
  project_version: z.string().optional(),
})
export type Selection = z.infer<typeof selection>

// PROPOSED: GET /api/capabilities. The UI shows only what the server says is available.
export const capabilities = z.object({
  mode: z.enum(['local', 'broker']),
  features: z.object({
    hub: z.boolean(),
    live: z.boolean(),
    ask: z.boolean(),
    dream: z.boolean(),
    task_write: z.boolean(),
    semantic_search: z.boolean(),
  }),
})
export type Capabilities = z.infer<typeof capabilities>

export const authSession = z.object({
  mode: z.string().optional(),
  provider: z.string(),
  username: z.string().nullable(),
  subject: z.string().nullable(),
  anonymous: z.boolean(),
  expires_at: z.union([z.string(), z.number()]).nullable(),
})
export type AuthSession = z.infer<typeof authSession>

export const indexState = z.enum(['offline', 'indexing', 'failed', 'ready', 'pending'])
export const project = z.object({
  id: z.string(),
  name: z.string(),
  dir: z.string().nullable(),
  version: z.string().nullable(),
  current: z.boolean(),
  index_state: indexState,
})
export type Project = z.infer<typeof project>
export const projectsPage = z.object({ items: z.array(project), cursor: z.string().optional() })

export const daemonStatus = z.object({ pid: z.number(), state: z.enum(['running', 'stopping']) })

// ── Now ─────────────────────────────────────────────────────────────────────
const sectionBase = {
  availability: z.enum(['available', 'no_corpus', 'failed']),
  total: z.number().nullable(),
  has_more: z.boolean().nullable(),
  error: z.enum(['forbidden', 'unavailable', 'invalid_data', 'limit_exceeded', 'counts_unavailable']).nullable(),
}
export const nowTask = z.object({ id: z.string(), session_id: z.string().nullish(), title: z.string(), owner: z.string(), updated_at: z.string() })
export const nowSession = z.object({
  id: z.string(),
  title: z.string(),
  owner: z.string(),
  updated_at: z.string(),
  completed_tasks: z.number(),
  total_tasks: z.number(),
})
export const nowMemory = z.object({ id: z.string(), title: z.string(), updated_by: z.string(), updated_at: z.string() })
export const nowKnowledge = z.object({ slug: z.string(), title: z.string(), updated_at: z.string().nullable() })
export const nowSnapshot = z.object({
  selection,
  snapshot: z.object({
    project_id: z.string(),
    generated_at: z.string(),
    sections: z.object({
      tasks: z.object({ ...sectionBase, items: z.array(nowTask) }),
      sessions: z.object({ ...sectionBase, items: z.array(nowSession) }),
      memories: z.object({ ...sectionBase, items: z.array(nowMemory) }),
      knowledge: z.object({ ...sectionBase, items: z.array(nowKnowledge) }),
    }),
  }),
})
export type NowSnapshot = z.infer<typeof nowSnapshot>

// ── Tasks ───────────────────────────────────────────────────────────────────
export const taskStatus = z.enum(['open', 'in_progress', 'completed', 'cancelled'])
export type TaskStatus = z.infer<typeof taskStatus>
export const commentKind = z.enum(['note', 'decision', 'problem', 'lesson', 'knowledge'])
export type CommentKind = z.infer<typeof commentKind>

const schedule = z.object({ start_date: z.string().optional(), end_date: z.string().optional(), due_date: z.string().optional() })
const progress = z.object({ summary: z.string(), next_step: z.string().optional(), at: z.number() })
const reference = z.object({
  target_kind: z.enum(['task', 'session', 'memory', 'knowledge']),
  scope: z.record(z.string(), z.string()),
  id: z.string(),
  context: z.string().nullable(),
  relation: z.string().nullable(),
  field: z.string().nullable(),
})
const historyEntry = z.object({ at: z.number(), actor: z.string(), kind: z.string(), fields_changed: z.array(z.string()).optional() })
const comment = z.object({ id: z.string(), kind: commentKind, body: z.string(), actor: z.string(), at: z.number() })

export const sessionHead = z.object({
  id: z.string(),
  title: z.string(),
  status: taskStatus,
  owner: z.string().optional(),
  completed_tasks: z.number(),
  total_tasks: z.number(),
  updated_at: z.number(),
})
export type SessionHead = z.infer<typeof sessionHead>
export const sessionHeads = z.object({ items: z.array(sessionHead) })

export const taskSummary = z.object({
  id: z.string(),
  session_id: z.string().nullish(),
  title: z.string(),
  task_type: z.string(),
  priority: z.number(),
  status: taskStatus,
  parent_id: z.string().optional(),
  depends_on: z.array(z.string()),
  schedule: schedule.optional(),
  owner: z.string().optional(),
  flagged: z.boolean(),
  ready: z.boolean(),
  created_at: z.number(),
  updated_at: z.number(),
})
export type TaskSummary = z.infer<typeof taskSummary>

export const catalogueItem = z.discriminatedUnion('kind', [
  taskSummary.extend({ kind: z.literal('task'), score: z.number().optional() }),
  sessionHead.extend({ kind: z.literal('session'), score: z.number().optional() }),
])
export const cataloguePage = z.object({ items: z.array(catalogueItem), cursor: z.string().optional() })

export const taskRecord = taskSummary.extend({
  kind: z.literal('task'),
  description: z.string().optional(),
  acceptance: z.array(z.string()),
  commit: z.string().optional(),
  progress: progress.optional(),
  references: z.array(reference),
  revision: z.number(),
  history: z.array(historyEntry).optional(),
  comments: z.array(comment).optional(),
})
export type TaskRecord = z.infer<typeof taskRecord>

export const sessionRecord = z.object({
  kind: z.literal('session'),
  id: z.string(),
  title: z.string(),
  description: z.string().optional(),
  strategy: z.string().optional(),
  status: taskStatus,
  owner: z.string().optional(),
  progress: progress.optional(),
  references: z.array(reference),
  revision: z.number(),
  created_at: z.number(),
  updated_at: z.number(),
  tasks: z.array(taskSummary),
  history: z.array(historyEntry).optional(),
})
export type SessionRecord = z.infer<typeof sessionRecord>

// PROPOSED: /api/tasks/save and /api/tasks/note, mirroring graphit_task_save / graphit_task_note.
export const saveResult = z.object({ id: z.string(), status: taskStatus })
export const noteResult = z.object({ id: z.string() })

// ── AST ─────────────────────────────────────────────────────────────────────
export const searchMode = z.enum(['fts', 'semantic', 'vector', 'hybrid'])
export type SearchMode = z.infer<typeof searchMode>
export const entity = z.object({
  entity_key: z.string(),
  uid: z.string().optional(),
  name: z.string(),
  kind: z.string(),
  path: z.string(),
  language: z.string().optional(),
  extent_status: z.enum(['Exact', 'Missing', 'NonExact', 'Conflict']).optional(),
  start_line: z.number().nullable(),
  end_line: z.number().nullable(),
  score: z.number().optional(),
  lexical_score: z.number().nullable().optional(),
  distance: z.number().nullable().optional(),
  rerank_score: z.number().optional(),
  rerank_rank: z.number().optional(),
})
export type Entity = z.infer<typeof entity>
export const astSearch = z.object({
  status: z.enum(['available', 'index_absent', 'model_disabled', 'model_unavailable', 'index_empty']),
  mode: searchMode.optional(),
  vector_status: z.string().optional(),
  results: z.array(entity),
})
export type AstSearch = z.infer<typeof astSearch>

export const astSource = z.object({
  origin: z.enum(['indexed', 'physical']),
  selection: z.object({
    source: z.string(),
    total_lines: z.number(),
    start_line: z.number().optional(),
    end_line: z.number().optional(),
  }),
})
export type AstSource = z.infer<typeof astSource>

const key = z.object({ type: z.enum(['string', 'int64']), value: z.string() })
const nodeId = z.object({ table: z.number(), row: z.string() })
const propValue = z.union([key, z.object({ type: z.literal('bool'), value: z.boolean() }), z.object({ type: z.literal('null') })])
export const graphNode = z.object({
  id: nodeId,
  label: z.string(),
  primary_key: z.object({ name: z.string(), value: key }),
  properties: z.array(z.object({ name: z.string(), value: propValue })),
})
export type GraphNode = z.infer<typeof graphNode>
export const neighborhood = z.object({
  anchor: nodeId,
  nodes: z.array(graphNode),
  edges: z.array(
    z.object({ from: nodeId, to: nodeId, relationship: z.string(), uid: z.string().optional() }),
  ),
  next_cursor: z.unknown().nullable(),
})
export type Neighborhood = z.infer<typeof neighborhood>

export const queryCell = z.object({ type: z.string(), value: z.unknown().optional() })
export type QueryCell = z.infer<typeof queryCell>
export const queryResult = z.object({ columns: z.array(z.string()), rows: z.array(z.array(queryCell)) })
export type QueryResult = z.infer<typeof queryResult>

export const contexts = z.object({
  current: selection.nullable(),
  contexts: z.array(selection),
  projects: z.array(z.object({ project_id: z.string(), name: z.string() })).optional(),
})
