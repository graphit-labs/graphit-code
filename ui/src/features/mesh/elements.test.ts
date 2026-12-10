// @vitest-environment node
import { describe, expect, it } from 'vitest'
import { meshEdge, meshGraph, meshImpact, meshSystemDetail } from '@/api/mesh'
import { meshGraphFixture, meshImpactFixture, meshLargeGraphFixture, meshSystemFixture, SYSTEM } from '@/mocks/fixtures/mesh'
import { buildElements, byDepth, endpointLabel, groupByKind, hiddenIds, impactHighlight, isIssue, matchSystems, targetText } from './elements'

const RESTRICTED = 'restricted system'
const graph = (mode: 'default' | 'all' = 'default') => meshGraph.parse(meshGraphFixture(mode))

describe('mesh wire shapes', () => {
  it('parse the mock fixtures (graph, system detail, impact)', () => {
    expect(graph('all').systems).toHaveLength(10)
    const detail = meshSystemDetail.parse(meshSystemFixture(SYSTEM.orders, 'release/1'))
    expect(detail.system.version).toBe('main')
    expect(detail.document.version).toBe('release/1')
    expect(detail.document.interfaces.map((i) => i.identity)).not.toContain('GET /orders/{}/items')
    const impact = meshImpact.parse(meshImpactFixture(SYSTEM.billing, 'main', 'grpc', 'billing.v1.Billing/Charge', 3))
    expect(impact.origin).toEqual({ system: SYSTEM.billing, version: 'main' })
    expect(impact.systems[0]).toMatchObject({ system: { name: 'orders' }, depth: 1, path: ['e04'] })
    expect(meshGraph.parse(meshLargeGraphFixture(300)).systems).toHaveLength(300)
  })

  it('give anonymous endpoints an empty version and default omitted item fields', () => {
    const anon = graph().edges.find((e) => e.id === 'e15')!
    expect(anon.from).toEqual({ system: 'anon:1', version: '' })
    expect(anon.evidence).toEqual([])
    const item = meshSystemDetail.parse({
      ...meshSystemFixture(SYSTEM.money),
      document: { ...meshSystemFixture(SYSTEM.money)!.document, interfaces: [{ kind: 'package', identity: 'npm:x', role: 'exports' }] },
    }).document.interfaces[0]!
    expect(item).toMatchObject({ origin: 'extracted', confidence: 'medium', attributes: {}, evidence: [] })
  })

  it('read an edge target as a string, tolerating the item form', () => {
    const base = graph().edges[0]!
    expect(meshEdge.parse({ ...base, target: 'api.stripe.com' }).target).toBe('api.stripe.com')
    expect(meshEdge.parse({ ...base, target: { project: 'mailer', version: 'main' } }).target).toBe('mailer')
  })

  it('reject a graph of another format and an unknown status', () => {
    expect(meshGraph.safeParse({ ...meshGraphFixture('default'), format: 'graphit.mesh/v1' }).success).toBe(false)
    const bad = meshGraphFixture('default')
    expect(meshGraph.safeParse({ ...bad, edges: [{ ...bad.edges[0], status: 'broken' }] }).success).toBe(false)
  })
})

describe('buildElements', () => {
  it('makes one node per system, a restricted one without a name, and ghosts for targets outside the mesh', () => {
    const elements = buildElements(graph(), RESTRICTED)
    expect(elements.nodes.filter((n) => !n.ghost)).toHaveLength(10)
    expect(elements.byKey.get('anon:1')).toMatchObject({ label: RESTRICTED, anonymous: true, version: null })
    expect(elements.nodes.filter((n) => n.ghost).map((n) => n.label).sort()).toEqual(['api.stripe.com', 'cargo:serde', 'mailer', 'rabbitmq:payments.settled'])
    expect(elements.links).toHaveLength(20)
    expect(elements.linkById.get('e12')?.target).toBe('ghost:http:api.stripe.com')
  })

  it('keeps one node per system with every version; the edges carry the versions', () => {
    const elements = buildElements(graph('all'), RESTRICTED)
    expect(elements.nodes.filter((n) => !n.ghost)).toHaveLength(10)
    const release = elements.linkById.get('e21')!
    expect(release.source).toBe(SYSTEM.orders)
    expect(endpointLabel(elements, release.edge.from, RESTRICTED, true)).toBe('orders@release/1')
    expect(endpointLabel(elements, release.edge.from, RESTRICTED)).toBe('orders')
    expect(endpointLabel(elements, { system: 'anon:1', version: '' }, RESTRICTED, true)).toBe(RESTRICTED)
  })

  it('hides edges that fail the filters and ghosts left without edges', () => {
    const elements = buildElements(graph(), RESTRICTED)
    const hidden = hiddenIds(elements, { kinds: ['http'], statuses: [] })
    expect(hidden.has('e04')).toBe(true)
    expect(hidden.has('e01')).toBe(false)
    expect(hidden.has('ghost:package:cargo:serde')).toBe(true)
    expect(hidden.has('ghost:http:api.stripe.com')).toBe(false)
    const drift = hiddenIds(elements, { kinds: [], statuses: ['drift'] })
    expect(elements.links.filter((l) => !drift.has(l.id)).map((l) => l.id)).toEqual(['e05', 'e07'])
  })

  it('finds systems by name, alias and restricted label', () => {
    const g = graph()
    const elements = buildElements(g, RESTRICTED)
    expect(matchSystems(g, elements, 'orders-svc').map((n) => n.label)).toEqual(['orders'])
    expect(matchSystems(g, elements, 'restricted')[0]?.anonymous).toBe(true)
    expect(matchSystems(g, elements, 'stripe')).toEqual([])
  })
})

describe('impact', () => {
  it('highlights the reached systems and the edges of their paths, grouped by depth', () => {
    const impact = meshImpact.parse(meshImpactFixture(SYSTEM.billing, 'main', 'grpc', 'billing.v1.Billing/Charge', 3))
    const highlight = impactHighlight(impact)
    expect(highlight.origin).toBe(SYSTEM.billing)
    expect(highlight.reached.get(SYSTEM.orders)).toBe(1)
    expect(highlight.reached.get(SYSTEM.gateway)).toBe(2)
    expect(highlight.reached.get('anon:1')).toBe(2)
    expect(highlight.links.has('e04')).toBe(true)
    expect(highlight.links.has('e01')).toBe(true)
    // billing reads orders' table, but billing is where the impact starts.
    expect(highlight.links.has('e20')).toBe(false)
    expect(byDepth(impact.systems).map(([depth, hits]) => [depth, hits.length])).toEqual([
      [1, 1],
      [2, 4],
    ])
  })
})

describe('helpers', () => {
  it('names targets, finds issues and groups by kind', () => {
    const g = graph()
    const edge = (id: string) => g.edges.find((e) => e.id === id)!
    expect(targetText(edge('e13'))).toBe('mailer')
    expect(targetText(edge('e10'))).toBe('rabbitmq:payments.settled')
    expect(g.edges.filter(isIssue).map((e) => e.id)).toEqual(['e03', 'e05', 'e07', 'e10', 'e13'])
    const detail = meshSystemDetail.parse(meshSystemFixture(SYSTEM.orders))
    expect(groupByKind(detail.document.interfaces, ['database', 'http', 'grpc']).map(([kind, items]) => [kind, items.length])).toEqual([
      ['database', 1],
      ['http', 3],
    ])
  })
})
