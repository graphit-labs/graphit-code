// @vitest-environment node
import { describe, expect, it } from 'vitest'
import { meshEdge, meshGraph, meshImpact, meshOutage, meshSystemDetail } from '@/api/mesh'
import { meshGraphFixture, meshImpactFixture, meshLargeGraphFixture, meshOutageFixture, meshSystemFixture, SYSTEM } from '@/mocks/fixtures/mesh'
import {
  buildElements,
  byDepth,
  byEffect,
  consumerEvidence,
  contractsInUse,
  endpointLabel,
  groupByKind,
  hiddenIds,
  impactHighlight,
  isIssue,
  matchSystems,
  outageHighlight,
  systemLabel,
  targetText,
  viaPath,
} from './elements'

const RESTRICTED = 'restricted system'
const graph = (mode: 'default' | 'all' = 'default') => meshGraph.parse(meshGraphFixture(mode))

describe('mesh wire shapes', () => {
  it('parse the mock fixtures (graph, system detail, impact)', () => {
    expect(graph('all').systems).toHaveLength(16)
    const detail = meshSystemDetail.parse(meshSystemFixture(SYSTEM.orders, 'release/1'))
    // The node is read at the version asked for; its versions list them all.
    expect(detail.system).toMatchObject({ version: 'release/1', versions: ['main', 'release/1'] })
    expect(detail.document.version).toBe('release/1')
    expect(detail.document.interfaces.map((i) => i.identity)).not.toContain('GET /orders/{}/items')
    const impact = meshImpact.parse(meshImpactFixture(SYSTEM.billing, 'main', 'grpc', 'billing.v1.Billing/Charge', 3))
    expect(impact.origin).toEqual({ system: SYSTEM.billing, version: 'main' })
    expect(impact.systems[0]).toMatchObject({ system: { name: 'orders' }, depth: 1, path: ['e04'] })
    expect(meshGraph.parse(meshLargeGraphFixture(300)).systems).toHaveLength(300)
  })

  it('default a node to a mapped project and read resources, outside systems and unmapped projects', () => {
    const { node: _node, mapped: _mapped, ...legacy } = graph().systems[0]!
    expect(meshGraph.parse({ ...meshGraphFixture('default'), systems: [legacy] }).systems[0]).toMatchObject({ node: 'project', mapped: true })
    const db = graph().systems.find((s) => s.id === SYSTEM.ordersDb)!
    expect(db).toMatchObject({ node: 'resource', name: 'postgres://orders-db', labels: { engine: ['postgres'], owner: [SYSTEM.orders] } })
    expect(graph().systems.find((s) => s.id === SYSTEM.stripe)).toMatchObject({ node: 'external', name: 'Stripe', aliases: ['api.stripe.com'], description: 'Card payments and refunds.' })
    expect(graph().systems.find((s) => s.id === SYSTEM.mailer)).toMatchObject({ node: 'project', name: 'mailer', mapped: false, versions: [] })
    expect(graph().systems.find((s) => s.id === SYSTEM.orders)).toMatchObject({ mapped: true, description: 'Takes, tracks and fulfils orders.' })
    expect(meshImpact.parse({ ...meshImpactFixture(SYSTEM.billing, 'main', 'grpc', 'x', 1), edges: undefined }).edges).toEqual([])
  })

  it('give anonymous endpoints an empty version and default omitted item fields', () => {
    const anon = graph().edges.find((e) => e.id === 'e15')!
    expect(anon.from).toEqual({ system: 'anon:1', version: '' })
    expect(anon.evidence).toEqual([])
    const item = meshSystemDetail.parse({
      ...meshSystemFixture(SYSTEM.money),
      document: { ...meshSystemFixture(SYSTEM.money)!.document, interfaces: [{ kind: 'package', identity: 'npm:x', role: 'exports' }] },
    }).document.interfaces[0]!
    expect(item).toMatchObject({ origin: 'agent', evidence: [] })
  })

  it('read an edge note and who recorded it', () => {
    const send = graph().edges.find((e) => e.id === 'e13')!
    expect(send).toMatchObject({ status: 'unresolved', to: { system: SYSTEM.mailer, version: '' }, origins: ['person'], note: 'mailer base URL comes from MAILER_URL' })
    expect(meshEdge.parse({ ...send, note: undefined }).note).toBeUndefined()
  })

  it('reject a graph of another format, an old status and an old origin', () => {
    expect(meshGraph.safeParse({ ...meshGraphFixture('default'), format: 'graphit.mesh.graph/v1' }).success).toBe(false)
    const bad = meshGraphFixture('default')
    expect(meshGraph.safeParse({ ...bad, edges: [{ ...bad.edges[0], status: 'ambiguous' }] }).success).toBe(false)
    expect(meshGraph.safeParse({ ...bad, edges: [{ ...bad.edges[0], origins: ['extracted'] }] }).success).toBe(false)
  })
})

describe('buildElements', () => {
  it('makes one node per system, resource, outside system and unmapped project, and ghosts only for edges without a target', () => {
    const elements = buildElements(graph(), RESTRICTED)
    expect(elements.nodes.filter((n) => !n.ghost)).toHaveLength(16)
    expect(elements.byKey.get('anon:1')).toMatchObject({ label: RESTRICTED, anonymous: true, unmapped: false, version: null, type: 'project' })
    expect(elements.byKey.get(SYSTEM.ordersDb)).toMatchObject({ label: 'postgres://orders-db', type: 'resource', engine: 'postgres', ghost: false })
    expect(elements.byKey.get(SYSTEM.stripe)).toMatchObject({ label: 'Stripe', type: 'external', ghost: false, unmapped: false })
    expect(elements.byKey.get(SYSTEM.mailer)).toMatchObject({ label: 'mailer', type: 'project', unmapped: true, anonymous: false })
    expect(elements.byKey.get(SYSTEM.reports)).toMatchObject({ label: 'reports', unmapped: false })
    expect(elements.nodes.filter((n) => n.ghost).map((n) => n.label)).toEqual(['rabbitmq:payments.settled'])
    expect(elements.links).toHaveLength(23)
    expect(elements.linkById.get('e12')?.target).toBe(SYSTEM.stripe)
    expect(elements.linkById.get('e13')?.target).toBe(SYSTEM.mailer)
    expect(elements.linkById.get('e24')?.target).toBe(SYSTEM.ordersDb)
  })

  it('names a project known only by its id after the id, and a restricted one as restricted', () => {
    const base = { anonymous: false, name: null }
    expect(systemLabel({ ...base, id: '01JNONAME00000000000000000' }, RESTRICTED)).toBe('01JNONAME00000000000000000')
    expect(systemLabel({ ...base, id: 'anon:7' }, RESTRICTED)).toBe(RESTRICTED)
    expect(systemLabel({ id: 'x', name: 'x-name', anonymous: true }, RESTRICTED)).toBe(RESTRICTED)
  })

  it('keeps one node per system with every version; the edges carry the versions', () => {
    const elements = buildElements(graph('all'), RESTRICTED)
    expect(elements.nodes.filter((n) => !n.ghost)).toHaveLength(16)
    const release = elements.linkById.get('e21')!
    expect(release.source).toBe(SYSTEM.orders)
    expect(endpointLabel(elements, release.edge.from, RESTRICTED, true)).toBe('orders@release/1')
    expect(endpointLabel(elements, release.edge.from, RESTRICTED)).toBe('orders')
    expect(endpointLabel(elements, { system: 'anon:1', version: '' }, RESTRICTED, true)).toBe(RESTRICTED)
  })

  it('hides edges that fail the filters, and ghosts, resources, outside systems and unmapped projects left without edges', () => {
    const elements = buildElements(graph(), RESTRICTED)
    const hidden = hiddenIds(elements, { kinds: ['http'], statuses: [] })
    expect(hidden.has('e04')).toBe(true)
    expect(hidden.has('e01')).toBe(false)
    expect(hidden.has('ghost:topic:rabbitmq:payments.settled')).toBe(true)
    expect(hidden.has(SYSTEM.stripe)).toBe(false)
    expect(hidden.has(SYSTEM.mailer)).toBe(false)
    expect(hiddenIds(elements, { kinds: ['grpc'], statuses: [] }).has(SYSTEM.mailer)).toBe(true)
    // A local project stays, edges or not.
    expect(hidden.has(SYSTEM.reports)).toBe(false)
    expect(hidden.has(SYSTEM.ordersDb)).toBe(true)
    expect(hidden.has(SYSTEM.orders)).toBe(false)
    expect(hiddenIds(elements, { kinds: ['resource'], statuses: [] }).has(SYSTEM.ordersDb)).toBe(false)
    const drift = hiddenIds(elements, { kinds: [], statuses: ['drift'] })
    expect(elements.links.filter((l) => !drift.has(l.id)).map((l) => l.id)).toEqual(['e05', 'e07'])
  })

  it('finds systems by name, alias and restricted label, and resources and outside systems by name, alias or engine', () => {
    const g = graph()
    const elements = buildElements(g, RESTRICTED)
    expect(matchSystems(g, elements, 'orders-svc').map((n) => n.label)).toEqual(['orders'])
    expect(matchSystems(g, elements, 'restricted')[0]?.anonymous).toBe(true)
    expect(matchSystems(g, elements, 'stripe').map((n) => n.key)).toEqual([SYSTEM.stripe])
    expect(matchSystems(g, elements, 'api.stripe.com').map((n) => n.label)).toEqual(['Stripe'])
    expect(matchSystems(g, elements, 'redis').map((n) => n.key)).toEqual([SYSTEM.gatewayCache])
    expect(matchSystems(g, elements, 'elasticsearch').map((n) => n.label)).toEqual(['elasticsearch://search-1'])
    expect(matchSystems(g, elements, 'mailer').map((n) => n.key)).toEqual([SYSTEM.mailer])
    expect(matchSystems(g, elements, 'rabbitmq')).toEqual([])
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

  it('gives each direct consumer the evidence of where it uses the interface', () => {
    const impact = meshImpact.parse(meshImpactFixture(SYSTEM.orders, 'main', 'http', 'GET /orders/{}', 3))
    expect(impact.edges.map((e) => e.id).sort()).toEqual(['e01', 'e14', 'e15'])
    expect(consumerEvidence(impact, SYSTEM.gateway).map((ev) => `${ev.path}:${ev.start_line}`)).toEqual(['src/proxy/orders.ts:12', 'src/proxy/orders.ts:40'])
    expect(consumerEvidence(impact, SYSTEM.analytics)).toEqual([])
    // No identity: every interface of the kind.
    const every = meshImpact.parse(meshImpactFixture(SYSTEM.orders, 'main', 'http', '', 1))
    expect(every.systems.map((s) => s.system.id).sort()).toEqual([SYSTEM.gateway, SYSTEM.anon].sort())
  })

  it('lists the contracts others use, most used first', () => {
    const detail = meshSystemDetail.parse(meshSystemFixture(SYSTEM.orders))
    const contracts = contractsInUse(detail.inbound)
    expect(contracts.map((c) => [c.kind, c.identity, c.consumers.length])).toEqual([
      ['http', 'GET /orders/{}', 2],
      ['topic', 'kafka:orders.created', 2],
      ['database', 'postgres:orders.orders', 1],
      ['graphql', 'query.order', 1],
      ['http', 'GET /health', 1],
    ])
  })
})

describe('outage', () => {
  it('takes synchronous consumers down and degrades those behind a topic', () => {
    const outage = meshOutage.parse(meshOutageFixture(SYSTEM.ordersDb, 6))
    expect(outage.origin).toMatchObject({ id: SYSTEM.ordersDb, node: 'resource' })
    expect(outage.systems.map((s) => [s.system.name, s.effect, s.depth])).toEqual([
      // By effect, depth, then id.
      ['orders', 'down', 1],
      ['billing', 'down', 1],
      ['edge-gateway', 'down', 2],
      [null, 'down', 2],
      ['analytics', 'down', 3],
      ['notifications', 'degraded', 2],
    ])
    const highlight = outageHighlight(outage)
    expect(highlight.origin).toBe(SYSTEM.ordersDb)
    expect(highlight.effects.get(SYSTEM.notifications)).toBe('degraded')
    expect(highlight.links.get('e24')).toBe('down')
    expect(highlight.links.get('e08')).toBe('degraded')
    expect(byEffect(outage.systems).map(([effect, groups]) => [effect, groups.map(([depth, hits]) => [depth, hits.length])])).toEqual([
      ['down', [[1, 2], [2, 2], [3, 1]]],
      ['degraded', [[2, 1]]],
    ])
    const elements = buildElements(graph(), RESTRICTED)
    const analytics = outage.systems.find((s) => s.system.name === 'analytics')!
    expect(viaPath(elements, analytics.path, RESTRICTED)).toBe(`orders → ${RESTRICTED}`)
  })

  it('follows an outside system, stops at the depth and never follows packages', () => {
    const stripe = meshOutage.parse(meshOutageFixture(SYSTEM.stripe, 1))
    expect(stripe.systems.map((s) => s.system.name)).toEqual(['billing'])
    const money = meshOutage.parse(meshOutageFixture(SYSTEM.money, 6))
    expect(money.systems).toEqual([])
    expect(meshOutageFixture('nope', 3)).toBeUndefined()
  })
})

describe('helpers', () => {
  it('names targets, finds issues and groups by kind', () => {
    const g = graph()
    const edge = (id: string) => g.edges.find((e) => e.id === id)!
    expect(targetText(edge('e10'))).toBe('rabbitmq:payments.settled')
    expect(g.edges.filter(isIssue).map((e) => e.id)).toEqual(['e05', 'e07', 'e10', 'e13'])
    const detail = meshSystemDetail.parse(meshSystemFixture(SYSTEM.orders))
    expect(groupByKind(detail.document.interfaces, ['database', 'http', 'grpc']).map(([kind, items]) => [kind, items.length])).toEqual([
      ['database', 1],
      ['http', 3],
    ])
  })
})
