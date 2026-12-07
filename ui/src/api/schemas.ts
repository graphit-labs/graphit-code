import { z } from 'zod'

/*
 * Shapes of the daemon's UI API, validated at the boundary.
 * Paths and fields follow crates/graphit-app (source_server/local_ui.rs and local_ui/api.rs,
 * task_protocol/output.rs, graph_server, project_now.rs, foreground_memory, foreground_knowledge).
 * Objects are loose: extra fields are tolerated, missing required ones fail.
 */

/** Who an actor id names. Replies that mention actor ids carry this map next to the data. */
export const actorInfo = z.object({ name: z.string(), kind: z.enum(['person', 'agent', 'unknown']) })
export type ActorInfo = z.infer<typeof actorInfo>
export const actors = z.record(z.string(), actorInfo)

export const selection = z.object({
  project_dir: z.string().optional(),
  project_id: z.string().optional(),
  project_version: z.string().optional(),
})
export type Selection = z.infer<typeof selection>

/**
 * The user's default agent (graphit-app agent_service.rs). Live, Ask and Dream run on it; when
 * it cannot, `unavailable` says why and `drivable` lists the agent ids that could.
 */
export const agentStatus = z.object({
  binding: z.string(),
  name: z.string(),
  available: z.boolean(),
  unavailable: z.string().nullish(),
  message: z.string().nullish(),
  drivable: z.array(z.string()).default([]),
})
export type AgentStatus = z.infer<typeof agentStatus>

// GET /api/capabilities. The UI shows only what the server says is available.
export const capabilities = z.object({
  mode: z.enum(['local', 'broker']),
  features: z.object({
    hub: z.boolean(),
    live: z.boolean(),
    ask: z.boolean(),
    dream: z.boolean(),
    status: z.boolean(),
    task_write: z.boolean(),
    memory_write: z.boolean(),
    semantic_search: z.boolean(),
  }),
  agent: agentStatus,
})
export type Capabilities = z.infer<typeof capabilities>

/** Local daemons answer with `mode` and `anonymous`; Broker sessions only name the account. */
export const authSession = z.object({
  mode: z.string().optional(),
  provider: z.string(),
  username: z.string().nullable(),
  subject: z.string().nullable(),
  anonymous: z.boolean().default(false),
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

/** Broker mode lists projects through the module contexts instead of /api/projects. */
export const contextsPage = z.object({
  current: selection.nullable(),
  contexts: z.array(selection),
  projects: z.array(z.object({ project_id: z.string(), name: z.string() })).optional(),
})

// GET /api/status
const device = z.object({ provider: z.string(), device_id: z.number(), fallback_reason: z.string().nullable() })
export const modelSlot = z.object({
  slot: z.string(),
  task: z.enum(['embedding', 'rerank']),
  model: z.string(),
  revision: z.string(),
  backend: z.string().nullable(),
  observation: z
    .object({ at: z.number(), model: z.string(), revision: z.string(), device: device.nullable(), error: z.string().nullable() })
    .nullable(),
})
export type ModelSlot = z.infer<typeof modelSlot>
// The automatic download of the local provider's models (local_model_downloads.rs).
export const modelDownload = z.object({
  state: z.enum(['downloading', 'ready', 'failed', 'disabled']),
  models: z.array(
    z.object({
      model: z.string(),
      task: z.enum(['embedding', 'rerank']),
      state: z.enum(['present', 'pending', 'downloading', 'failed']),
      received_bytes: z.number(),
      total_bytes: z.number(),
    }),
  ),
  received_bytes: z.number(),
  total_bytes: z.number(),
  attempts: z.number(),
  error: z.object({ code: z.string(), message: z.string() }).optional(),
  retry_in_seconds: z.number().optional(),
})
export type ModelDownload = z.infer<typeof modelDownload>
export const status = z.object({
  daemon: z.object({ pid: z.number(), state: z.enum(['running', 'stopping']), version: z.string() }),
  models: z.object({ configured: z.boolean(), slots: z.array(modelSlot), download: modelDownload.nullish() }),
})
export type Status = z.infer<typeof status>

// POST /api/index/status and /api/index/run (index_control.rs)
const phase = z.object({
  state: z.string(),
  observed_at: z.number().nullable().optional(),
  last_completed_at: z.number().nullable().optional(),
  last_error: z.string().nullable().optional(),
})
// How much of a corpus has vectors in the active embedding space (graphit-core embedding_coverage.rs).
export const coverage = z.object({
  state: z.enum(['complete', 'partial', 'none']),
  embedded: z.number(),
  total: z.number(),
})
export type Coverage = z.infer<typeof coverage>
const moduleCoverage = z.union([coverage, z.object({ state: z.enum(['no_corpus', 'unobserved']) })])
export const embeddingStatus = z.object({
  state: z.enum(['complete', 'reembedding', 'no_model']),
  space: z
    .object({ model: z.string(), revision: z.string(), space_id: z.string(), dimensions: z.number() })
    .nullable(),
  modules: z.record(z.string(), moduleCoverage),
})
export type EmbeddingStatus = z.infer<typeof embeddingStatus>
export const indexStatus = z.object({
  accepted: z.boolean(),
  supervisor_available: z.boolean(),
  state: z.enum(['running', 'pending', 'failed', 'no_corpus', 'completed', 'unobserved']),
  embeddings: embeddingStatus.optional(),
  observation: z.object({
    phases: z.record(z.string(), phase),
    running: z.boolean(),
    last_batch_error: z.string().nullable(),
  }),
})
export type IndexStatus = z.infer<typeof indexStatus>

// POST /api/dream/status
export const dreamStatus = z.object({
  enabled: z.boolean(),
  worker_attached: z.boolean(),
  idle_timeout_seconds: z.number(),
  max_duration_seconds: z.number(),
})
export type DreamStatus = z.infer<typeof dreamStatus>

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
  progress_summary: z.string().nullish(),
  next_step: z.string().nullish(),
})
export const nowMemory = z.object({ id: z.string(), title: z.string(), updated_by: z.string(), updated_at: z.string() })
export const nowKnowledge = z.object({ slug: z.string(), title: z.string(), updated_at: z.string().nullable() })
export const nowSnapshot = z.object({
  actors: actors.optional(),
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
  progress_summary: z.string().optional(),
  next_step: z.string().optional(),
})
export type SessionHead = z.infer<typeof sessionHead>
export const sessionHeads = z.object({ items: z.array(sessionHead), actors: actors.optional() })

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
export const cataloguePage = z.object({ items: z.array(catalogueItem), cursor: z.string().optional(), actors: actors.optional() })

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

// /api/tasks/save and /api/tasks/note: graphit_task_save / graphit_task_note on existing records.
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
  semantic: coverage.optional(),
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

// POST /api/ast/symbol and /api/ast/impact (local_ui/api.rs)
export const symbolEntity = z.object({
  kind: z.string(),
  entity_key: z.string(),
  name: z.string(),
  path: z.string(),
  start_line: z.number().nullable(),
  end_line: z.number().nullable(),
  language: z.string().nullable(),
  distance: z.number().nullable().optional(),
})
export type SymbolEntity = z.infer<typeof symbolEntity>
export const symbol = z.object({ entity: symbolEntity })
export const impact = z.object({ status: z.enum(['available', 'no_relations']), items: z.array(symbolEntity) })
export type Impact = z.infer<typeof impact>

// ── Memory ──────────────────────────────────────────────────────────────────
export const memoryClass = z.enum(['fact', 'skill', 'tension', 'decision', 'convention', 'correction'])
export type MemoryClass = z.infer<typeof memoryClass>
export const memory = z.object({
  id: z.string(),
  revision: z.number(),
  title: z.string(),
  body: z.string(),
  attributes: z.object({ classification: memoryClass.nullish(), mandatory: z.boolean(), important: z.boolean() }),
  tags: z.array(z.string()),
  references: z.array(z.unknown()),
  created_by: z.string(),
  updated_by: z.string(),
  created_at: z.number(),
  updated_at: z.number(),
})
export type Memory = z.infer<typeof memory>
export const memoryList = z.object({
  actors: actors.optional(),
  native: z.object({ state: z.string(), memories: z.array(memory).optional() }),
})
export const memoryGet = z.object({ actors: actors.optional(), native: z.object({ memory: memory.nullish() }) })
export const memorySearch = z.object({
  actors: actors.optional(),
  native: z.object({
    state: z.string(),
    mode: z.string().optional(),
    reason: z.string().optional(),
    hits: z.array(z.object({ current: memory.nullish(), matched: memory, deleted: z.boolean(), score: z.number().optional() })).optional(),
  }),
})
/** One change to a memory: who made it and the record before and after. */
export const memoryRevision = z.object({ actor: z.string(), before: memory.nullish(), after: memory.nullish() })
export type MemoryRevision = z.infer<typeof memoryRevision>
export const memoryHistory = z.object({
  actors: actors.optional(),
  native: z.object({
    current: memory.nullish(),
    deleted: z.boolean(),
    revisions: z.array(memoryRevision),
    creation: z.object({ actor: z.string(), memory }).nullish(),
  }),
})
export type MemoryHistory = z.infer<typeof memoryHistory>
export const memoryWrite = z.object({ id: z.string(), revision: z.number().optional() })

// ── Knowledge ───────────────────────────────────────────────────────────────
export const knowledgeHead = z.object({ slug: z.string(), title: z.string(), updated_at: z.string().nullable(), source_path: z.string().nullish() })
export type KnowledgeHead = z.infer<typeof knowledgeHead>
export const knowledgeHeads = z.object({ native: z.object({ state: z.string(), heads: z.array(knowledgeHead).optional() }) })
export const knowledgeDocument = z.object({
  slug: z.string(),
  title: z.string(),
  body: z.string(),
  source_path: z.string().nullish(),
  previous: z.object({ slug: z.string(), title: z.string() }).nullish(),
  next: z.object({ slug: z.string(), title: z.string() }).nullish(),
})
export type KnowledgeDocument = z.infer<typeof knowledgeDocument>
export const knowledgePage = z.object({
  native: z.object({
    state: z.string(),
    page: z.object({ state: z.enum(['found', 'page_absent', 'published_empty']), document: knowledgeDocument.optional() }).optional(),
  }),
})
export const knowledgeSearch = z.object({
  native: z.object({
    state: z.string(),
    total: z.number().optional(),
    hits: z
      .array(z.object({ slug: z.string(), title: z.string(), preview: z.object({ text: z.string(), truncated: z.boolean() }).nullish() }))
      .optional(),
  }),
})
export const knowledgeLint = z.object({
  state: z.string(),
  issue_count: z.number().optional(),
  findings: z
    .array(
      z.object({
        code: z.string(),
        severity: z.string(),
        location: z.object({ slug: z.string().nullish(), source_path: z.string().nullish(), field: z.string().nullish(), line: z.number().nullish() }),
        message: z.string(),
      }),
    )
    .optional(),
})
export type KnowledgeLint = z.infer<typeof knowledgeLint>

// ── Hub (Broker mode) ───────────────────────────────────────────────────────
export const fileKind = z.enum(['skill', 'command', 'workflow', 'agent', 'rule', 'mcp', 'language', 'power', 'hook'])
export type FileKind = z.infer<typeof fileKind>
export const NATIVE_BINDINGS = ['claude', 'codex', 'cursor', 'kiro-v3', 'opencode', 'antigravity', 'qwen', 'kimi'] as const
export type NativeBinding = (typeof NATIVE_BINDINGS)[number]
// The daemon omits a missing description rather than sending null.
const hubDisplay = z.object({ name: z.string(), description: z.string().nullish(), tags: z.array(z.string()) }).nullable()
export const installedLibrary = z.object({
  artifact_type: z.enum(['ast', 'knowledge', 'language']),
  id: z.string(),
  version: z.string(),
  producer: z.string(),
  origin: z.string(),
  provider: z.string().nullable(),
  display: hubDisplay,
})
export type InstalledLibrary = z.infer<typeof installedLibrary>
export const installedLibraries = z.object({ entries: z.array(installedLibrary), next_offset: z.number().nullable() })
/** One reason an installation stays (graphit_hub::registry::Owner). */
export const hubOwner = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('direct') }),
  z.object({ kind: z.literal('broker') }),
  z.object({ kind: z.literal('power'), producer: z.string(), id: z.string(), binding: z.string() }),
])
export type HubOwner = z.infer<typeof hubOwner>
const fileTarget = z.union([
  z.object({ kind: z.literal('global_cache') }),
  z.object({ kind: z.literal('checkout') }),
  z.object({ kind: z.literal('native_binding'), binding: z.string() }),
  z.object({ kind: z.literal('shared_adapter'), adapter: z.string() }),
])
export const installedFile = z.object({
  artifact_type: fileKind,
  id: z.string(),
  version: z.string(),
  producer: z.string(),
  target: fileTarget,
  source_origin: z.string(),
  display: hubDisplay,
  /** Why it stays installed: you, the Broker, or each installed power that lists it. */
  owners: z.array(hubOwner).default([]),
})
export type InstalledFile = z.infer<typeof installedFile>
export const installedFiles = z.object({ entries: z.array(installedFile), next_offset: z.number().nullable() })
export const publishers = z.object({ projects: z.array(z.object({ id: z.string(), name: z.string() })), next_cursor: z.string().nullable() })
export const catalogArtifact = z.object({
  artifact_type: z.string(),
  id: z.string(),
  name: z.string(),
  description: z.string().nullish(),
  tags: z.array(z.string()),
  author: z.string().nullish(),
  latest: z.string().nullish(),
  versions: z.array(z.string()),
})
export type CatalogArtifact = z.infer<typeof catalogArtifact>
export const catalogPage = z.object({ producer: z.string(), artifacts: z.array(catalogArtifact), next_cursor: z.string().nullable() })
export const hubOutcome = z.object({ status: z.string(), operation: z.string() }).passthrough()

// ── Live search (knowledge_live::wire; local mode: live_local.rs) ───────────
/** The default agent with the models it lists; an empty list means only the agent's own default. */
export const liveAgent = agentStatus.extend({ models: z.array(z.object({ id: z.string(), name: z.string() })) })
export type LiveAgent = z.infer<typeof liveAgent>
export const liveAgents = z.object({ agents: z.array(liveAgent) })
export const liveSelection = z.object({
  source: z.string(),
  project_id: z.string().nullish(),
  instance_id: z.string().nullish(),
  project_kind: z.string().nullish(),
  type: z.string(),
  id: z.string(),
  version: z.string(),
})
export type LiveSelection = z.infer<typeof liveSelection>
export const liveState = z.enum(['preparing', 'ready', 'running', 'failed', 'closed'])
export const liveSession = z.object({
  id: z.string(),
  project: z.object({ project_id: z.string(), project_version: z.string() }),
  binding: z.string(),
  agent: liveSelection,
  artifacts: z.array(liveSelection),
  title: z.string().nullish(),
  model: z.string(),
  state: liveState,
  cursor: z.object({ generation: z.string(), sequence: z.string() }),
  created_at: z.string(),
  updated_at: z.string(),
})
export type LiveSession = z.infer<typeof liveSession>
export const liveEventData = z.discriminatedUnion('type', [
  z.object({ type: z.literal('state'), state: liveState }),
  z.object({ type: z.literal('prep'), message: z.string() }).passthrough(),
  z.object({ type: z.literal('prompt'), text: z.string() }),
  z.object({ type: z.literal('text'), text: z.string() }),
  z.object({ type: z.literal('thinking'), text: z.string() }),
  z.object({ type: z.literal('tool_use'), tool_call_id: z.string(), name: z.string().nullish(), title: z.string(), input: z.unknown() }),
  z.object({ type: z.literal('tool_result'), tool_call_id: z.string(), output: z.unknown(), is_error: z.boolean() }),
  z.object({ type: z.literal('stdout'), text: z.string() }),
  z.object({ type: z.literal('stderr'), text: z.string() }),
  z.object({ type: z.literal('error'), code: z.string() }),
  z.object({ type: z.literal('turn_done'), outcome: z.enum(['completed', 'cancelled', 'failed']), joined: z.boolean(), clean: z.boolean() }),
])
export type LiveEventData = z.infer<typeof liveEventData>
export const liveEvent = z.object({ sequence: z.string(), turn_id: z.string().nullish(), data: liveEventData })
export type LiveEvent = z.infer<typeof liveEvent>
export const liveReplay = z.object({ session: liveSession, events: z.array(liveEvent) })
export const liveSessions = z.object({ sessions: z.array(liveSession) })
/** Broker mode: installed Hub contexts and agents a session may use. */
export const liveCatalog = z.object({
  entries: z.array(
    z.object({ id: z.string(), name: z.string(), description: z.string().nullish(), project_name: z.string().nullish(), type: z.string(), ref: liveSelection, unavailable: z.string().nullish() }),
  ),
  projects: z.array(z.object({ project_id: z.string(), project_version: z.string() })),
  bindings: z.array(liveAgent),
})
export type LiveCatalog = z.infer<typeof liveCatalog>
