import { keepPreviousData, queryOptions, useQuery } from '@tanstack/react-query'
import { z } from 'zod'
import { get } from './client'

/*
 * Service mesh: how the systems (Graphit projects) depend on each other, per version.
 * Shapes follow the wire contract in docs/architecture/service_mesh.md ("Wire contract"):
 * `graphit.mesh/v1` documents, the `graphit.mesh.graph/v1` graph, the `graphit.mesh.system/v1`
 * system detail and `graphit.mesh.impact/v1`. As elsewhere in the UI, objects are loose: extra
 * fields are tolerated, missing required ones fail.
 */

export const MESH_KINDS = ['http', 'grpc', 'graphql', 'topic', 'package', 'database'] as const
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

export const MESH_ROLES = ['serves', 'publishes', 'owns', 'exports', 'calls', 'subscribes', 'links', 'reads', 'writes'] as const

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
 * One node per system, also with `version=all`: `version` is its default version and
 * `versions` every stored one. An anonymous system (`anon:<n>`) has no name, version or aliases.
 */
export const meshSystem = z.object({
  id: z.string(),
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
  /** Null for `unresolved` and `external` edges. */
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
})
export type MeshImpact = z.infer<typeof meshImpact>

// ── Queries ──────────────────────────────────────────────────────────────────

/** How far the impact of an interface is followed through consumer edges. */
export const IMPACT_DEPTH = 3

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
