import { keepPreviousData, queryOptions, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { z } from 'zod'
import { get, post } from './client'

/*
 * Service mesh: how the systems (Graphit projects) depend on each other, per version.
 * Shapes follow the wire contract in docs/architecture/service_mesh.md ("Wire contract"):
 * `graphit.mesh/v1` documents, the `graphit.mesh.graph/v1` graph, the `graphit.mesh.system/v1`
 * system detail, `graphit.mesh.impact/v1`, `graphit.mesh.outage/v1` and the local-only
 * `graphit.mesh.declarations/v1` (the `.graphit/mesh.yaml` of a project). As elsewhere in the UI, objects are loose: extra
 * fields are tolerated, missing required ones fail.
 */

/** `resource`: infrastructure a system connects to (database server, cache, broker…), `engine://host[/name]`. */
export const MESH_KINDS = ['http', 'grpc', 'graphql', 'topic', 'package', 'database', 'resource'] as const
export const meshKind = z.enum(MESH_KINDS)
export type MeshKind = z.infer<typeof meshKind>

export const EDGE_STATUSES = ['resolved', 'ambiguous', 'external', 'drift', 'unresolved'] as const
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

const origin = z.enum(['extracted', 'declared', 'agent'])
export type MeshOrigin = z.infer<typeof origin>

export const MESH_ROLES = ['serves', 'publishes', 'owns', 'exports', 'calls', 'subscribes', 'links', 'reads', 'writes', 'uses'] as const
export type MeshRole = (typeof MESH_ROLES)[number]

/** An interface (provided) or a dependency (consumed) of one project version. Empty fields are omitted. */
export const meshItem = z.object({
  kind: meshKind,
  identity: z.string(),
  role: z.enum(MESH_ROLES),
  version: z.string().optional(),
  attributes: z.record(z.string(), z.string()).default({}),
  /** A declaration's or agent's explicit provider. */
  target: z.object({ project: z.string(), version: z.string().optional() }).optional(),
  origin: origin.default('extracted'),
  confidence: z.enum(['high', 'medium', 'low']).default('medium'),
  evidence: z.array(meshEvidence).default([]),
  note: z.string().optional(),
})
export type MeshItem = z.infer<typeof meshItem>

/** One end of an edge: a system at a version. An anonymous system's version is "". */
export const meshEndpoint = z.object({ system: z.string(), version: z.string() })
export type MeshEndpoint = z.infer<typeof meshEndpoint>

/**
 * What a graph node stands for: a Graphit project, a resource systems connect to
 * (`resource:<engine>://<host>`, or `resource:<identity>@<project>` when local to one system) or a
 * host outside the mesh (`external:<host>`). Only projects have a document.
 */
export const MESH_NODE_TYPES = ['project', 'resource', 'external'] as const
export const meshNodeType = z.enum(MESH_NODE_TYPES)
export type MeshNodeType = z.infer<typeof meshNodeType>

/**
 * One node per system, also with `version=all`: `version` is its default version and
 * `versions` every stored one. An anonymous system (`anon:<n>`) has no name, version or aliases.
 * Resource and external nodes are named after their identity or host; their `labels` may hold
 * `engine`, `owner` (project ids) and `local_to` (a project id).
 */
export const meshSystem = z.object({
  id: z.string(),
  node: meshNodeType.default('project'),
  name: z.string().nullable(),
  anonymous: z.boolean(),
  version: z.string().nullable(),
  versions: z.array(z.string()).default([]),
  aliases: z.array(z.string()).default([]),
  labels: z.record(z.string(), z.array(z.string())).default({}),
  interfaces: z.number().int(),
  dependencies: z.number().int(),
  updated_at: z.string().optional(),
})
export type MeshSystem = z.infer<typeof meshSystem>

export const meshEdge = z.object({
  id: z.string(),
  kind: meshKind,
  identity: z.string(),
  from: meshEndpoint,
  /** Null for `unresolved` edges and external packages; an external host is an `external:` node. */
  to: meshEndpoint.nullable(),
  status: edgeStatus,
  origins: z.array(origin).default([]),
  version: z.string().optional(),
  /**
   * The project a declaration named, else the host the code called. A string on the wire; an
   * item-style `{project, version}` is tolerated and read as its project.
   */
  target: z.union([z.string(), z.object({ project: z.string(), version: z.string().optional() }).transform((value) => value.project)]).optional(),
  /** Every provider of an `ambiguous` edge; `to` is the first by name. */
  candidates: z.array(meshEndpoint).default([]),
  evidence: z.array(meshEvidence).default([]),
})
export type MeshEdge = z.infer<typeof meshEdge>

export const meshGraph = z.object({
  format: z.literal('graphit.mesh.graph/v1'),
  scope: meshScope,
  systems: z.array(meshSystem),
  edges: z.array(meshEdge),
})
export type MeshGraph = z.infer<typeof meshGraph>

export const meshDocument = z.object({
  format: z.literal('graphit.mesh/v1'),
  project: z.object({ id: z.string(), name: z.string() }),
  version: z.string(),
  commit: z.string().optional(),
  generated_at: z.string(),
  digest: z.string(),
  aliases: z.array(z.string()).default([]),
  interfaces: z.array(meshItem).default([]),
  dependencies: z.array(meshItem).default([]),
})
export type MeshDocument = z.infer<typeof meshDocument>

/** One system at one version: its node, its document and the edges into and out of it. */
export const meshSystemDetail = z.object({
  format: z.literal('graphit.mesh.system/v1'),
  scope: meshScope,
  system: meshSystem,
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
  format: z.literal('graphit.mesh.impact/v1'),
  scope: meshScope,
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
  format: z.literal('graphit.mesh.outage/v1'),
  scope: meshScope,
  origin: meshSystem,
  systems: z.array(meshOutageHit),
  edges: z.array(meshEdge).default([]),
})
export type MeshOutage = z.infer<typeof meshOutage>

/** Where a declaration says a dependency is used; `line` and `end_line` are optional. */
export const meshDeclaredEvidence = z.object({ path: z.string(), line: z.number().int().optional(), end_line: z.number().int().optional() })

/** One `provides` or `consumes` entry of `.graphit/mesh.yaml`. An absent origin means `declared`. */
export const meshDeclared = z.object({
  kind: meshKind,
  identity: z.string(),
  role: z.enum(MESH_ROLES).optional(),
  version: z.string().optional(),
  attributes: z.record(z.string(), z.string()).optional(),
  target: z.object({ project: z.string(), version: z.string().optional() }).optional(),
  origin: z.enum(['declared', 'agent']).default('declared'),
  evidence: z.array(meshDeclaredEvidence).default([]),
  note: z.string().optional(),
})
export type MeshDeclared = z.infer<typeof meshDeclared>

export const meshIgnore = z.object({ kind: meshKind, identity: z.string() })
export type MeshIgnore = z.infer<typeof meshIgnore>

/** A project's `.graphit/mesh.yaml` at a version (local scope only). */
export const meshDeclarations = z.object({
  format: z.literal('graphit.mesh.declarations/v1'),
  system: z.object({ id: z.string(), name: z.string() }),
  version: z.string(),
  file: z.string(),
  declarations: z.object({
    aliases: z.array(z.string()).default([]),
    provides: z.array(meshDeclared).default([]),
    consumes: z.array(meshDeclared).default([]),
    ignore: z.array(meshIgnore).default([]),
  }),
})
export type MeshDeclarations = z.infer<typeof meshDeclarations>

export const DECLARATION_SIDES = ['provides', 'consumes', 'ignore', 'alias'] as const
export type DeclarationSide = (typeof DECLARATION_SIDES)[number]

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

export function meshGraphQuery(version: MeshVersionMode, kind?: MeshKind) {
  return queryOptions({
    queryKey: ['mesh', 'graph', { version, kind: kind ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh${search({ version, kind })}`, meshGraph, signal),
    staleTime: 30_000,
    placeholderData: keepPreviousData,
  })
}

export function useMeshGraph(version: MeshVersionMode, kind?: MeshKind) {
  return useQuery(meshGraphQuery(version, kind))
}

export function useMeshSystem(project: string | undefined, version: string | undefined) {
  return useQuery({
    queryKey: ['mesh', 'system', { project, version: version ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh/system${search({ project, version })}`, meshSystemDetail, signal),
    enabled: !!project,
    staleTime: 30_000,
  })
}

export type ImpactRequest = { project: string; version?: string | null; kind: MeshKind; identity: string; depth?: number }

export function useMeshImpact(request: ImpactRequest | undefined) {
  const depth = request?.depth ?? IMPACT_DEPTH
  return useQuery({
    queryKey: ['mesh', 'impact', request ? { project: request.project, version: request.version ?? null, kind: request.kind, identity: request.identity, depth } : null],
    queryFn: ({ signal }) =>
      get(`/api/mesh/impact${search({ project: request!.project, version: request!.version, kind: request!.kind, identity: request!.identity, depth })}`, meshImpact, signal),
    enabled: !!request,
    staleTime: 30_000,
  })
}

export type OutageRequest = { project: string; depth?: number }

/** What is affected if a node (project, resource or outside host) goes down. */
export function useMeshOutage(request: OutageRequest | undefined) {
  const depth = request?.depth ?? OUTAGE_DEPTH
  return useQuery({
    queryKey: ['mesh', 'outage', request ? { project: request.project, depth } : null],
    queryFn: ({ signal }) => get(`/api/mesh/outage${search({ project: request!.project, depth })}`, meshOutage, signal),
    enabled: !!request,
    staleTime: 30_000,
    placeholderData: keepPreviousData,
  })
}

/** A project's declarations at a version. Local scope only: pass no project otherwise. */
export function useMeshDeclarations(project: string | undefined, version: string | undefined) {
  return useQuery({
    queryKey: ['mesh', 'declarations', { project, version: version ?? null }],
    queryFn: ({ signal }) => get(`/api/mesh/declarations${search({ project, version })}`, meshDeclarations, signal),
    enabled: !!project,
    staleTime: 30_000,
  })
}

export type MeshEvidenceInput = { path: string; line?: number; end_line?: number }

/** What `POST /api/mesh/save` writes into `.graphit/mesh.yaml`; `kind` is required except for an alias. */
export type MeshSaveInput = {
  side: DeclarationSide
  kind?: MeshKind
  identity: string
  role?: MeshRole
  version?: string
  attributes?: Record<string, string>
  /** A project id or name. */
  target?: string
  target_version?: string
  evidence?: MeshEvidenceInput[]
  note?: string
}

export type MeshDeleteInput = { side: DeclarationSide; kind?: MeshKind; identity: string; target?: string }

/** The project version whose `.graphit/mesh.yaml` changes. */
export type MeshWriteSelection = { project: string; version: string }

const meshWritten = z.object({ file: z.string().optional(), system: z.unknown().optional(), version: z.string().optional(), digest: z.string().optional() })

function writeBody(selection: MeshWriteSelection, input: object) {
  return { selection: { project_id: selection.project, project_version: selection.version }, input }
}

/** Saves or deletes a declaration; every mesh read is refreshed afterwards. */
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
