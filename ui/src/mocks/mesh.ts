import { http, HttpResponse } from 'msw'
import { MESH_KINDS, type MeshKind } from '@/api/mesh'
import { mockScenario } from './control'
import { meshGraphFixture, meshImpactFixture, meshLargeGraphFixture, meshLargeImpactSource, meshLargeSystemFixture, meshSystemFixture } from './fixtures/mesh'
import { fail, latency } from './util'

/*
 * Service mesh reads (docs/architecture/service_mesh.md, "Endpoints"): the graph, one system's
 * detail and the impact of an interface. The daemon resolves them locally or reads the Broker's.
 */

async function guard() {
  await latency()
  if (mockScenario() === 'error') return fail(503, 'mesh_unavailable', 'The daemon could not read the mesh documents.')
  return undefined
}

const isKind = (value: string | null): value is MeshKind => !!value && (MESH_KINDS as readonly string[]).includes(value)

export const meshHandlers = [
  http.get('/api/mesh', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const version = params.get('version') ?? 'default'
    if (version !== 'default' && version !== 'all') return fail(400, 'invalid_arguments', 'version must be default or all')
    const kind = params.get('kind')
    if (kind && !isKind(kind)) return fail(400, 'invalid_arguments', 'unknown kind')
    if (mockScenario() === 'empty') return HttpResponse.json({ format: 'graphit.mesh.graph/v1', scope: 'local', systems: [], edges: [] })
    if (mockScenario() === 'large') {
      const graph = meshLargeGraphFixture()
      return HttpResponse.json(kind ? { ...graph, edges: graph.edges.filter((e) => e.kind === kind) } : graph)
    }
    return HttpResponse.json(meshGraphFixture(version, kind ?? undefined))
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
    const identity = params.get('identity')
    if (!project || !identity || !isKind(kind)) return fail(400, 'invalid_arguments', 'project, kind and identity are required')
    const depth = Math.min(Math.max(Number(params.get('depth') ?? 3) || 3, 1), 10)
    const mesh = mockScenario() === 'large' ? meshLargeImpactSource() : undefined
    const version = params.get('version') || (meshSystemFixture(project)?.document.version ?? 'main')
    return HttpResponse.json(meshImpactFixture(project, version, kind, identity, depth, mesh))
  }),
]
