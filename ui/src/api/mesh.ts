import { keepPreviousData, queryOptions, useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { z } from 'zod'
import { get, post } from './client'

/*
 * Service mesh: what each system (Graphit project) provides and consumes, and the systems,
 * resources and outside systems it depends on, per version. Agents keep each project's
 * `.graphit/mesh.yaml` current as they work, and people edit it here. Shapes follow
 * crates/graphit-mesh/src/model.rs and file.rs: the `graphit.mesh/v2` document, the
 * `graphit.mesh.graph/v2` graph, the `graphit.mesh.system/v2` system detail,
 * `graphit.mesh.impact/v2`, `graphit.mesh.outage/v2`, `graphit.mesh.lookup/v1` (registered
 * systems a name may mean) and the local-only `graphit.mesh.file/v1` (a project's mesh file).
 * Every change is kept as a revision (history.rs), so reads take `at` to answer for a past moment.
 * As elsewhere in the UI, objects are loose: extra fields are tolerated, missing required ones fail.
 */

/** `resource`: infrastructure a system connects to (database server, cache, broker…), `engine://host[/name]`. */
export const MESH_KINDS = ['http', 'grpc', 'graphql', 'topic', 'package', 'database', 'resource'] as const
export const meshKind = z.enum(MESH_KINDS)
export type MeshKind = z.infer<typeof meshKind>

/**
 * `resolved`: the target provides what is used. `drift`: the target's mesh does not list it.
 * `external`: the target is a system outside Graphit. `unresolved`: the target's mesh is not in
 * this view, or the entry names no target.
 */
export const EDGE_STATUSES = ['resolved', 'drift', 'external', 'unresolved'] as const
export const edgeStatus = z.enum(EDGE_STATUSES)
export type EdgeStatus = z.infer<typeof edgeStatus>

/** Where the graph comes from: this machine's projects, or the Broker's complete mesh. */
export const meshScope = z.enum(['local', 'broker'])
export type MeshScope = z.infer<typeof meshScope>

export const MESH_VERSION_MODES = ['default', 'all'] as const
export type MeshVersionMode = (typeof MESH_VERSION_MODES)[number]

export const meshEvidence = z.object({
  path: z.string(),
  start_line: z.number().int(),
  end_line: z.number().int(),
})
export type MeshEvidence = z.infer<typeof meshEvidence>

/** Who recorded an entry: an agent while working on the code, or a person (UI or CLI). */
export const MESH_ORIGINS = ['agent', 'person'] as const
const origin = z.enum(MESH_ORIGINS)
export type MeshOrigin = z.infer<typeof origin>

export const MESH_ROLES = ['serves', 'publishes', 'owns', 'exports', 'calls', 'subscribes', 'links', 'reads', 'writes', 'uses'] as const
export type MeshRole = (typeof MESH_ROLES)[number]

/**
 * The system a dependency points at: a Graphit project (`project`, with the `name` it had when
 * the entry was recorded) or an outside system registered in `externals` (`external`, its id).
 */
export const meshTarget = z.object({
  project: z.string().optional(),
  name: z.string().optional(),
  external: z.string().optional(),
  version: z.string().optional(),
})
export type MeshTarget = z.infer<typeof meshTarget>

/** The graph node a target names: a project id or `external:<id>`. */
export function targetNode(target: MeshTarget | undefined): string | undefined {
  if (!target) return undefined
  if (target.project) return target.project
  if (target.external) return `external:${target.external}`
  return undefined
}

/** A system outside Graphit that systems use (a SaaS API, a partner, a legacy system). Its node is `external:<id>`. */
export const meshExternal = z.object({
  id: z.string(),
  name: z.string(),
  aliases: z.array(z.string()).default([]),
  note: z.string().optional(),
})
export type MeshExternal = z.infer<typeof meshExternal>

/** An interface (provided) or a dependency (consumed) of one project version. Empty fields are omitted. */
export const meshItem = z.object({
  kind: meshKind,
  identity: z.string(),
  role: z.enum(MESH_ROLES),
  version: z.string().optional(),
  target: meshTarget.optional(),
  origin: origin.default('agent'),
  evidence: z.array(meshEvidence).default([]),
  note: z.string().optional(),
})
export type MeshItem = z.infer<typeof meshItem>

/** One end of an edge: a system at a version. An anonymous system's, a resource's or an outside system's version is "". */
export const meshEndpoint = z.object({ system: z.string(), version: z.string() })
export type MeshEndpoint = z.infer<typeof meshEndpoint>

/**
 * What a graph node stands for: a Graphit project, a resource systems connect to
 * (`resource:<engine>://<host>`, or `resource:<identity>@<project>` when local to one system) or a
 * system outside Graphit (`external:<id>`). Only mapped projects have a document.
 */
export const MESH_NODE_TYPES = ['project', 'resource', 'external'] as const
export const meshNodeType = z.enum(MESH_NODE_TYPES)
export type MeshNodeType = z.infer<typeof meshNodeType>

/**
 * One node per system, also with `version=all`: `version` is its default version and
 * `versions` every stored one. An anonymous system (`anon:<n>`) has no name, version or aliases.
 * A project with `mapped: false` is one other systems point at whose mesh is not in this view
 * (named as they wrote it, if at all). Resources are named after their identity, outside systems
 * after their registration; a resource's `labels` may hold `engine`, `owner` (project ids) and
 * `local_to` (a project id).
 */
export const meshSystem = z.object({
  id: z.string(),
  node: meshNodeType.default('project'),
  name: z.string().nullable(),
  description: z.string().optional(),
  anonymous: z.boolean(),
  version: z.string().nullable(),
  versions: z.array(z.string()).default([]),
  aliases: z.array(z.string()).default([]),
  labels: z.record(z.string(), z.array(z.string())).default({}),
  interfaces: z.number().int(),
  dependencies: z.number().int(),
  updated_at: z.string().optional(),
  mapped: z.boolean().default(true),
})
export type MeshSystem = z.infer<typeof meshSystem>

export const meshEdge = z.object({
  id: z.string(),
  kind: meshKind,
  identity: z.string(),
  from: meshEndpoint,
  /** Null when the entry names no target; otherwise the target's node (a project, resource or `external:` node). */
  to: meshEndpoint.nullable(),
  status: edgeStatus,
  origins: z.array(origin).default([]),
  version: z.string().optional(),
  evidence: z.array(meshEvidence).default([]),
  note: z.string().optional(),
})
export type MeshEdge = z.infer<typeof meshEdge>

export const meshGraph = z.object({
  format: z.literal('graphit.mesh.graph/v2'),
  scope: meshScope,
  /** The moment in the past this answers for; absent for the latest mesh. */
  as_of: z.string().nullish(),
  systems: z.array(meshSystem),
  edges: z.array(meshEdge),
})
export type MeshGraph = z.infer<typeof meshGraph>

export const meshDocument = z.object({
  format: z.literal('graphit.mesh/v2'),
  project: z.object({ id: z.string(), name: z.string() }),
  version: z.string(),
  commit: z.string().optional(),
  generated_at: z.string(),
  digest: z.string(),
  description: z.string().optional(),
  aliases: z.array(z.string()).default([]),
  externals: z.array(meshExternal).default([]),
  interfaces: z.array(meshItem).default([]),
  dependencies: z.array(meshItem).default([]),
})
export type MeshDocument = z.infer<typeof meshDocument>

/** A revision's number in its system version, and when it was recorded. */
export const meshRevisionRef = z.object({ revision: z.number().int(), recorded_at: z.string() })
export type MeshRevisionRef = z.infer<typeof meshRevisionRef>

/** One system at one version: its node, its document and the edges into and out of it. */
export const meshSystemDetail = z.object({
  format: z.literal('graphit.mesh.system/v2'),
  scope: meshScope,
  /** The moment in the past this answers for; absent for the latest mesh. */
  as_of: z.string().nullish(),
  system: meshSystem,
  revision: meshRevisionRef.nullish(),
  document: meshDocument,
  inbound: z.array(meshEdge),
  outbound: z.array(meshEdge),
})
export type MeshSystemDetail = z.infer<typeof meshSystemDetail>

export const meshImpactHit = z.object({
  system: meshSystem,
  depth: z.number().int().min(1),
  /** Edge ids from the changed interface to this system, nearest first. */
  path: z.array(z.string()),
})
export type MeshImpactHit = z.infer<typeof meshImpactHit>

/** Systems reached from an interface through consumer edges, nearest first. */
export const meshImpact = z.object({
  format: z.literal('graphit.mesh.impact/v2'),
  scope: meshScope,
  /** The moment in the past this answers for; absent for the latest mesh. */
  as_of: z.string().nullish(),
  origin: meshEndpoint,
  kind: meshKind,
  identity: z.string(),
  systems: z.array(meshImpactHit),
  /** Every edge on a path, with the consumer's evidence: where each consumer uses the contract. */
  edges: z.array(meshEdge).default([]),
})
export type MeshImpact = z.infer<typeof meshImpact>

export const OUTAGE_EFFECTS = ['down', 'degraded'] as const
export type OutageEffect = (typeof OUTAGE_EFFECTS)[number]

export const meshOutageHit = z.object({
  system: meshSystem,
  /** `down`: reached only through synchronous dependencies; `degraded`: a topic on every path. */
  effect: z.enum(OUTAGE_EFFECTS),
  depth: z.number().int().min(1),
  /** Edge ids from the failed node to this system, nearest first. */
  path: z.array(z.string()),
})
export type MeshOutageHit = z.infer<typeof meshOutageHit>

/** Systems affected, directly or through others, when one node becomes unavailable. Packages never carry it. */
export const meshOutage = z.object({
  format: z.literal('graphit.mesh.outage/v2'),
  scope: meshScope,
  /** The moment in the past this answers for; absent for the latest mesh. */
  as_of: z.string().nullish(),
  origin: meshSystem,
  systems: z.array(meshOutageHit),
  edges: z.array(meshEdge).default([]),
})
export type MeshOutage = z.infer<typeof meshOutage>

/** Where in the code an entry of the mesh file is provided or used; lines are optional. */
export const meshFileEvidence = z.object({ path: z.string(), line: z.number().int().optional(), end_line: z.number().int().optional() })
export type MeshFileEvidence = z.infer<typeof meshFileEvidence>

/** One `provides` or `consumes` entry of `.graphit/mesh.yaml`. An absent origin means `agent`. */
export const meshEntry = z.object({
  kind: meshKind,
  identity: z.string(),
  role: z.enum(MESH_ROLES).optional(),
  version: z.string().optional(),
  target: meshTarget.optional(),
  origin: origin.default('agent'),
  evidence: z.array(meshFileEvidence).default([]),
  note: z.string().optional(),
})
export type MeshEntry = z.infer<typeof meshEntry>

/** A project's `.graphit/mesh.yaml`: the whole mesh of that system at one version. */
export const meshFile = z.object({
  description: z.string().optional(),
  aliases: z.array(z.string()).default([]),
  provides: z.array(meshEntry).default([]),
  consumes: z.array(meshEntry).default([]),
  externals: z.array(meshExternal).default([]),
})
export type MeshFile = z.infer<typeof meshFile>

/** Whether a mesh file records no relation and no outside system yet. */
export const isEmptyMeshFile = (mesh: MeshFile) => mesh.provides.length === 0 && mesh.consumes.length === 0 && mesh.externals.length === 0

export const MESH_FILE = '.graphit/mesh.yaml'

/** `GET /api/mesh/file`: a local project's mesh file at a version (local scope only). */
export const meshFileResponse = z.object({
  format: z.literal('graphit.mesh.file/v1'),
  system: z.object({ id: z.string(), name: z.string() }),
  version: z.string(),
  mesh: meshFile,
  file: z.string().default(MESH_FILE),
})
export type MeshFileResponse = z.infer<typeof meshFileResponse>

/** A registered system a lookup found: `exact` when its id, name or an alias is the query, `similar` when it only looks like it. */
export const meshKnown = z.object({
  id: z.string(),
  node: meshNodeType,
  name: z.string().nullable(),
  aliases: z.array(z.string()).default([]),
  mapped: z.boolean(),
  match: z.enum(['exact', 'similar']),
})
export type MeshKnown = z.infer<typeof meshKnown>

export const meshLookup = z.object({
  format: z.literal('graphit.mesh.lookup/v1'),
  query: z.string(),
  systems: z.array(meshKnown),
})
export type MeshLookup = z.infer<typeof meshLookup>

/** One difference between two revisions; `fields` names what differs in a changed entry. */
export const meshChange = z.object({
  change: z.enum(['added', 'changed', 'removed']),
  part: z.enum(['description', 'alias', 'external', 'interface', 'dependency']),
  kind: meshKind.optional(),
  identity: z.string().default(''),
  role: z.enum(MESH_ROLES).optional(),
  target: z.string().optional(),
  name: z.string().optional(),
  text: z.string().optional(),
  fields: z.array(z.string()).default([]),
})
export type MeshChange = z.infer<typeof meshChange>

export const meshRevision = meshRevisionRef.extend({
  commit: z.string().optional(),
  latest: z.boolean(),
  /** The version left the mesh here: its branch is no longer indexed (Broker). */
  retired: z.boolean().default(false),
  added: z.number().int(),
  changed: z.number().int(),
  removed: z.number().int(),
  /** The first changes from the revision before; the counts cover all of them. */
  changes: z.array(meshChange),
})
export type MeshRevision = z.infer<typeof meshRevision>

const projectRef = z.object({ id: z.string(), name: z.string() })

/** A page of one system version's revisions, newest first. */
export const meshHistory = z.object({
  format: z.literal('graphit.mesh.history/v1'),
  scope: meshScope,
  system: projectRef,
  version: z.string(),
  versions: z.array(z.string()),
  revisions: z.array(meshRevision),
  next: z.number().int().nullable(),
})
export type MeshHistory = z.infer<typeof meshHistory>

export const meshComparison = z.object({
  format: z.literal('graphit.mesh.compare/v1'),
  scope: meshScope,
  system: projectRef,
  version: z.string(),
  from: meshRevisionRef,
  to: meshRevisionRef,
  changes: z.array(meshChange),
})
export type MeshComparison = z.infer<typeof meshComparison>

/** An entry of any revision a search found: `current` when the latest one still has it. */
export const meshHistoryHit = z.object({
  system: projectRef,
  version: z.string(),
  part: meshChange.shape.part,
  kind: meshKind.optional(),
  identity: z.string().default(''),
  target: z.string().optional(),
  name: z.string().optional(),
  text: z.string().optional(),
  current: z.boolean(),
  first: meshRevisionRef,
  last: meshRevisionRef,
  removed: meshRevisionRef.optional(),
})
export type MeshHistoryHit = z.infer<typeof meshHistoryHit>

export const meshHistorySearch = z.object({
  format: z.literal('graphit.mesh.search/v1'),
  scope: meshScope,
  query: z.string(),
  total: z.number().int(),
  hits: z.array(meshHistoryHit),
})

// ── Queries ──────────────────────────────────────────────────────────────────

/** How far the impact of an interface is followed through consumer edges. */
export const IMPACT_DEPTH = 3
/** How far an outage is followed by default, and the deepest the page offers. */
export const OUTAGE_DEPTH = 6
export const OUTAGE_MAX_DEPTH = 8

function search(params: Record<string, string | number | undefined | null>): string {
  const query = new URLSearchParams()
  for (const [key, value] of Object.entries(params)) if (value !== undefined && value !== null && value !== '') query.set(key, String(value))
  const text = query.toString()
  return text ? `?${text}` : ''
}

export function meshGraphQuery(version: MeshVersionMode, at?: string) {
  return queryOptions({
    queryKey: ['mesh', 'graph', { version, at: at ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh${search({ version, at })}`, meshGraph, signal),
    staleTime: 30_000,
    placeholderData: keepPreviousData,
  })
}

/** The mesh now, or as it was `at` a past moment. */
export function useMeshGraph(version: MeshVersionMode, at?: string) {
  return useQuery(meshGraphQuery(version, at))
}

export function useMeshSystem(project: string | undefined, version: string | undefined, at?: string) {
  return useQuery({
    queryKey: ['mesh', 'system', { project, version: version ?? null, at: at ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh/system${search({ project, version, at })}`, meshSystemDetail, signal),
    enabled: !!project,
    staleTime: 30_000,
  })
}

export type ImpactRequest = { project: string; version?: string | null; kind: MeshKind; identity: string; depth?: number; at?: string }

export function useMeshImpact(request: ImpactRequest | undefined) {
  const depth = request?.depth ?? IMPACT_DEPTH
  return useQuery({
    queryKey: ['mesh', 'impact', request ? { project: request.project, version: request.version ?? null, kind: request.kind, identity: request.identity, depth, at: request.at ?? null } : null],
    queryFn: ({ signal }) =>
      get(`/api/mesh/impact${search({ project: request!.project, version: request!.version, kind: request!.kind, identity: request!.identity, depth, at: request!.at })}`, meshImpact, signal),
    enabled: !!request,
    staleTime: 30_000,
  })
}

export type OutageRequest = { project: string; depth?: number; at?: string }

/** What is affected if a node (project, resource or outside system) goes down. */
export function useMeshOutage(request: OutageRequest | undefined) {
  const depth = request?.depth ?? OUTAGE_DEPTH
  return useQuery({
    queryKey: ['mesh', 'outage', request ? { project: request.project, depth, at: request.at ?? null } : null],
    queryFn: ({ signal }) => get(`/api/mesh/outage${search({ project: request!.project, depth, at: request!.at })}`, meshOutage, signal),
    enabled: !!request,
    staleTime: 30_000,
    placeholderData: keepPreviousData,
  })
}

/** A system version's revisions, newest first, a page at a time. */
export function useMeshHistory(project: string, version: string | undefined) {
  return useInfiniteQuery({
    queryKey: ['mesh', 'history', { project, version: version ?? null }],
    queryFn: ({ signal, pageParam }) => get(`/api/mesh/history${search({ project, version, before: pageParam })}`, meshHistory, signal),
    initialPageParam: undefined as number | undefined,
    getNextPageParam: (page) => page.next ?? undefined,
    staleTime: 30_000,
  })
}

/** What changed in a system version from a revision to its latest one. */
export function useMeshCompare(project: string, version: string, from: number | undefined) {
  return useQuery({
    queryKey: ['mesh', 'compare', { project, version, from: from ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh/compare${search({ project, version, revision: from })}`, meshComparison, signal),
    enabled: from !== undefined,
    staleTime: 30_000,
  })
}

/** Entries of every revision, current or removed, that match a text. */
export function useMeshHistorySearch(query: string) {
  const text = query.trim()
  return useQuery({
    queryKey: ['mesh', 'search', text],
    queryFn: ({ signal }) => get(`/api/mesh/search${search({ query: text })}`, meshHistorySearch, signal),
    enabled: text.length > 0,
    staleTime: 10_000,
    placeholderData: keepPreviousData,
  })
}

/** A local project's mesh file at a version (its checkout's when omitted). Local scope only: pass no project otherwise. */
export function useMeshFile(project: string | undefined, version: string | undefined) {
  return useQuery({
    queryKey: ['mesh', 'file', { project, version: version ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh/file${search({ project, version })}`, meshFileResponse, signal),
    enabled: !!project,
    staleTime: 30_000,
  })
}

/** Registered systems a name, alias, host or id may refer to, exact matches first; every one for an empty query. */
export function lookupMesh(query: string, node?: MeshNodeType, signal?: AbortSignal) {
  return get(`/api/mesh/lookup${search({ query: query.trim(), node })}`, meshLookup, signal)
}

export function useMeshLookup(query: string, node?: MeshNodeType, enabled = true) {
  return useQuery({
    queryKey: ['mesh', 'lookup', { query: query.trim(), node: node ?? null }],
    queryFn: ({ signal }) => lookupMesh(query, node, signal),
    enabled,
    staleTime: 10_000,
    placeholderData: keepPreviousData,
  })
}

/** What a write changes: a relation's side, an alias, an outside system or the description. */
export const MESH_WRITE_SIDES = ['provides', 'consumes', 'alias', 'external', 'description'] as const
export type MeshWriteSide = (typeof MESH_WRITE_SIDES)[number]

export type MeshEvidenceInput = { path: string; line?: number; end_line?: number }

/**
 * What `POST /api/mesh/save` writes into `.graphit/mesh.yaml` (the daemon records UI writes with
 * the `person` origin). `identity` is the interface or dependency identity, the alias, the outside
 * system's id or the description.
 */
export type MeshSaveInput = {
  side: MeshWriteSide
  kind?: MeshKind
  identity: string
  role?: MeshRole
  version?: string
  /** A project id, name or alias, or `external:<id>`. */
  target?: string
  /** The name of a project not installed here, named by its id. */
  target_name?: string
  target_version?: string
  /** An outside system's display name. */
  name?: string
  /** An outside system's other names and hosts. */
  aliases?: string[]
  evidence?: MeshEvidenceInput[]
  note?: string
  /** Systems a conflict offered that were checked and are not this one. */
  confirm_distinct?: string[]
}

/** `target` removes only the entry pointing at that system (an id, name or `external:<id>`). */
export type MeshDeleteInput = { side: MeshWriteSide; kind?: MeshKind; identity?: string; target?: string }

/** The project version whose `.graphit/mesh.yaml` changes; without a version, its checkout's. */
export type MeshWriteSelection = { project: string; version?: string }

export const meshWritten = z.object({
  file: z.string().optional(),
  system: z.unknown().optional(),
  version: z.string().optional(),
  digest: z.string().optional(),
  identity: z.string().optional(),
  target: meshTarget.optional(),
  /** The node of an outside system just registered (`external:<id>`). */
  external: z.string().optional(),
})
export type MeshWritten = z.infer<typeof meshWritten>

/**
 * The id an outside system is registered under, as the daemon writes it: lower case, letters and
 * digits, other runs as one `-` (`Stripe API` → `stripe-api`).
 */
export function externalSlug(text: string): string {
  let slug = ''
  for (const c of text.trim().replace(/^external:/, '')) {
    if (/[a-z0-9]/i.test(c)) slug += c.toLowerCase()
    else if (slug && !slug.endsWith('-')) slug += '-'
  }
  return slug.replace(/-+$/, '')
}

function writeBody(selection: MeshWriteSelection, input: object) {
  return { selection: { project_id: selection.project, ...(selection.version ? { project_version: selection.version } : {}) }, input }
}

/** Saves or deletes an entry of a mesh file; every mesh read is refreshed afterwards. */
export function useMeshWrite() {
  const client = useQueryClient()
  const invalidate = () => client.invalidateQueries({ queryKey: ['mesh'] })
  return {
    save: useMutation({
      mutationFn: ({ selection, input }: { selection: MeshWriteSelection; input: MeshSaveInput }) => post('/api/mesh/save', writeBody(selection, input), meshWritten),
      onSuccess: invalidate,
    }),
    remove: useMutation({
      mutationFn: ({ selection, input }: { selection: MeshWriteSelection; input: MeshDeleteInput }) => post('/api/mesh/delete', writeBody(selection, input), meshWritten),
      onSuccess: invalidate,
    }),
  }
}
