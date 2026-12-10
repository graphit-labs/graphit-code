import { http, HttpResponse } from 'msw'
import { DECLARATION_SIDES, MESH_KINDS, MESH_ROLES, type DeclarationSide, type MeshDeclared, type MeshEdge, type MeshIgnore, type MeshKind } from '@/api/mesh'
import { mockMode, mockScenario } from './control'
import {
  meshDeclarationsSeed,
  meshGraphFixture,
  meshImpactFixture,
  meshLargeGraphFixture,
  meshLargeImpactSource,
  meshLargeSystemFixture,
  meshOutageFixture,
  meshSystemFixture,
  type MeshDeclarationsSeed,
} from './fixtures/mesh'
import { fail, latency } from './util'

/*
 * Service mesh (docs/architecture/service_mesh.md, "Endpoints"): the graph, one system's detail,
 * the impact of an interface and the outage of a node, which the daemon resolves locally or reads
 * from the Broker; and, locally only, a project's `.graphit/mesh.yaml` with save and delete. The
 * declarations are kept in memory, and the graph follows their ignore rules and chosen providers.
 */

async function guard() {
  await latency()
  if (mockScenario() === 'error') return fail(503, 'mesh_unavailable', 'The daemon could not read the mesh documents.')
  return undefined
}

const isKind = (value: unknown): value is MeshKind => typeof value === 'string' && (MESH_KINDS as readonly string[]).includes(value)
const scope = () => (mockMode() === 'broker' ? 'broker' : 'local')

let declarations: MeshDeclarationsSeed = meshDeclarationsSeed()

export function resetMesh() {
  declarations = meshDeclarationsSeed()
}

const ignored = (rules: MeshIgnore[], edge: MeshEdge) =>
  rules.some((rule) => rule.kind === edge.kind && (rule.identity.endsWith('*') ? edge.identity.startsWith(rule.identity.slice(0, -1)) : rule.identity === edge.identity))

/** The graph as the declarations leave it: ignored dependencies gone, chosen providers resolved. */
function declared<G extends { systems: Array<{ id: string; name: string | null; version: string | null }>; edges: MeshEdge[] }>(graph: G): G {
  const projectOf = (text: string) => graph.systems.find((s) => s.id === text || s.name?.toLowerCase() === text.toLowerCase())
  const edges = graph.edges.flatMap((edge) => {
    const entry = declarations[`${edge.from.system}@${edge.from.version}`]
    if (!entry) return [edge]
    if (ignored(entry.ignore, edge)) return []
    if (edge.status !== 'unresolved' && edge.status !== 'ambiguous') return [edge]
    // The first declared provider that names a known project.
    const chosen = entry.consumes
      .filter((c) => c.kind === edge.kind && c.identity === edge.identity && c.target)
      .map((c) => ({ target: c.target!.project, provider: projectOf(c.target!.project) }))
      .find((c) => c.provider)
    if (!chosen?.provider) return [edge]
    const to = { system: chosen.provider.id, version: chosen.provider.version ?? '' }
    return [{ ...edge, to, status: 'resolved' as const, candidates: [], origins: [...new Set([...edge.origins, 'declared' as const])], target: chosen.target }]
  })
  return { ...graph, edges }
}

type SaveInput = {
  side?: string
  kind?: unknown
  identity?: string
  role?: string
  version?: string
  target?: string
  target_version?: string
  note?: string
  evidence?: Array<{ path: string; line?: number; end_line?: number }>
}

const INTERFACE_ROLES = ['serves', 'publishes', 'owns', 'exports']

/** The identity checks the daemon makes, enough for the forms to meet each error. */
function validIdentity(kind: MeshKind | undefined, identity: string): boolean {
  if (!identity.trim()) return false
  switch (kind) {
    case 'http':
      return /^[A-Z]+ \/\S*$/.test(identity)
    case 'resource':
      return /^[a-z][a-z0-9+]*:\/\/[^/\s]+(\/\S+)?$/.test(identity)
    case 'topic':
    case 'package':
      return /^[a-z0-9]+:\S+$/.test(identity)
    default:
      return !/\s/.test(identity)
  }
}

type Body = { selection?: { project_id?: string; project_version?: string }; input?: SaveInput }

async function writeRequest(request: Request): Promise<{ key: string; project: string; version: string; input: SaveInput; side: DeclarationSide } | Response> {
  if (request.headers.get('x-graphit-request') !== 'ui') return fail(403, 'local_origin_required')
  if (scope() === 'broker') return fail(404, 'mesh_declarations_local_only')
  const body = (await request.json().catch(() => ({}))) as Body
  const project = body.selection?.project_id
  const version = body.selection?.project_version
  const input = body.input ?? {}
  if (!project || !version) return fail(400, 'invalid_selection')
  if (!meshSystemFixture(project, version)) return fail(404, 'mesh_system_not_found')
  if (!(DECLARATION_SIDES as readonly string[]).includes(input.side ?? '')) return fail(400, 'invalid_arguments', 'side must be provides, consumes, ignore or alias')
  const side = input.side as DeclarationSide
  if (side !== 'alias' && !isKind(input.kind)) return fail(400, 'kind_required')
  return { key: `${project}@${version}`, project, version, input, side }
}

const entryOf = (key: string, project: string, version: string) =>
  (declarations[key] ??= { name: meshSystemFixture(project, version)?.document.project.name ?? project, aliases: [], provides: [], consumes: [], ignore: [] })

const written = (verb: 'saved' | 'deleted', key: string, project: string, version: string) =>
  HttpResponse.json({ [verb]: true, file: '.graphit/mesh.yaml', system: { id: project, name: declarations[key]?.name ?? project }, version, digest: `${key.length}`.padStart(64, '0') })

export const meshHandlers = [
  http.get('/api/mesh', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const version = params.get('version') ?? 'default'
    if (version !== 'default' && version !== 'all') return fail(400, 'invalid_arguments', 'version must be default or all')
    const kind = params.get('kind')
    if (kind && !isKind(kind)) return fail(400, 'invalid_arguments', 'unknown kind')
    if (mockScenario() === 'empty') return HttpResponse.json({ format: 'graphit.mesh.graph/v1', scope: scope(), systems: [], edges: [] })
    if (mockScenario() === 'large') {
      const graph = meshLargeGraphFixture()
      return HttpResponse.json(kind ? { ...graph, edges: graph.edges.filter((e) => e.kind === kind) } : graph)
    }
    return HttpResponse.json(declared(meshGraphFixture(version, kind ?? undefined, scope())))
  }),

  http.get('/api/mesh/system', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    if (!project) return fail(400, 'invalid_arguments', 'project is required')
    const detail = mockScenario() === 'large' ? meshLargeSystemFixture(project) : meshSystemFixture(project, params.get('version'))
    return detail ? HttpResponse.json(detail) : fail(404, 'mesh_system_not_found')
  }),

  http.get('/api/mesh/impact', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    const kind = params.get('kind')
    // No identity: every interface of the kind.
    const identity = params.get('identity') ?? ''
    if (!project || !isKind(kind)) return fail(400, 'invalid_arguments', 'project and kind are required')
    const depth = Math.min(Math.max(Number(params.get('depth') ?? 3) || 3, 1), 10)
    const mesh = mockScenario() === 'large' ? meshLargeImpactSource() : undefined
    const version = params.get('version') || (meshSystemFixture(project)?.document.version ?? 'main')
    return HttpResponse.json(meshImpactFixture(project, version, kind, identity, depth, mesh))
  }),

  http.get('/api/mesh/outage', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    if (!project) return fail(400, 'invalid_arguments', 'project is required')
    const depth = Number(params.get('depth') ?? 6)
    if (!Number.isInteger(depth) || depth < 1 || depth > 12) return fail(400, 'invalid_arguments', 'depth must be 1 to 12')
    const outage = meshOutageFixture(project, depth, mockScenario() === 'large' ? meshLargeImpactSource() : undefined)
    return outage ? HttpResponse.json({ ...outage, scope: scope() }) : fail(404, 'mesh_system_not_found')
  }),

  http.get('/api/mesh/declarations', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    if (scope() === 'broker') return fail(404, 'mesh_declarations_local_only')
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    if (!project) return fail(400, 'invalid_arguments', 'project is required')
    const detail = meshSystemFixture(project, params.get('version'))
    if (!detail) return fail(404, 'mesh_system_not_found')
    const version = detail.document.version
    const entry = declarations[`${project}@${version}`]
    return HttpResponse.json({
      format: 'graphit.mesh.declarations/v1',
      system: { id: project, name: detail.document.project.name },
      version,
      file: '.graphit/mesh.yaml',
      declarations: { aliases: entry?.aliases ?? [], provides: entry?.provides ?? [], consumes: entry?.consumes ?? [], ignore: entry?.ignore ?? [] },
    })
  }),

  http.post('/api/mesh/save', async ({ request }) => {
    await latency()
    const parsed = await writeRequest(request)
    if (parsed instanceof Response) return parsed
    const { key, project, version, input, side } = parsed
    const identity = (input.identity ?? '').trim()
    const kind = side === 'alias' ? undefined : (input.kind as MeshKind)
    if (side === 'alias' ? !identity || /\s/.test(identity) : !validIdentity(kind, identity)) return fail(400, 'invalid_identity')
    if (input.role) {
      if (!(MESH_ROLES as readonly string[]).includes(input.role)) return fail(400, 'invalid_arguments', 'unknown role')
      const provided = INTERFACE_ROLES.includes(input.role)
      if ((side === 'provides' && !provided) || (side === 'consumes' && provided)) return fail(400, 'role_does_not_fit_side')
    }
    const entry = entryOf(key, project, version)
    if (side === 'alias') {
      if (!entry.aliases.includes(identity)) entry.aliases.push(identity)
    } else if (side === 'ignore') {
      if (!entry.ignore.some((rule) => rule.kind === kind && rule.identity === identity)) entry.ignore.push({ kind: kind!, identity })
    } else {
      const declaredEntry: MeshDeclared = {
        kind: kind!,
        identity,
        origin: 'declared',
        evidence: input.evidence ?? [],
        ...(input.role ? { role: input.role as MeshDeclared['role'] } : {}),
        ...(input.version ? { version: input.version } : {}),
        ...(input.target ? { target: { project: input.target, ...(input.target_version ? { version: input.target_version } : {}) } } : {}),
        ...(input.note ? { note: input.note } : {}),
      }
      const list = entry[side]
      const at = list.findIndex((d) => d.kind === kind && d.identity === identity && (side === 'provides' || (d.target?.project ?? '') === (input.target ?? '') || !d.target))
      if (at >= 0) list[at] = declaredEntry
      else list.push(declaredEntry)
    }
    return written('saved', key, project, version)
  }),

  http.post('/api/mesh/delete', async ({ request }) => {
    await latency()
    const parsed = await writeRequest(request)
    if (parsed instanceof Response) return parsed
    const { key, project, version, input, side } = parsed
    const entry = declarations[key]
    const identity = input.identity ?? ''
    let removed = false
    if (entry) {
      if (side === 'alias') {
        removed = entry.aliases.includes(identity)
        entry.aliases = entry.aliases.filter((a) => a !== identity)
      } else if (side === 'ignore') {
        const before = entry.ignore.length
        entry.ignore = entry.ignore.filter((rule) => !(rule.kind === input.kind && rule.identity === identity))
        removed = entry.ignore.length < before
      } else {
        const before = entry[side].length
        entry[side] = entry[side].filter((d) => !(d.kind === input.kind && d.identity === identity && (!input.target || d.target?.project === input.target)))
        removed = entry[side].length < before
      }
    }
    return removed ? written('deleted', key, project, version) : fail(404, 'declaration_not_found')
  }),
]
