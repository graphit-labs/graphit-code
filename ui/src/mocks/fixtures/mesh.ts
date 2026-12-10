import type { MeshDeclared, MeshEdge, MeshEvidence, MeshIgnore, MeshItem, MeshKind, MeshSystem } from '@/api/mesh'
import { PROJECT, at } from './ids'

/*
 * A small service mesh: nine systems the caller can see, one it cannot (`anon:1`), three
 * resources (the orders Postgres server, a Redis local to the gateway, a search cluster), one
 * host outside the mesh (api.stripe.com), every relation kind and every edge status. `orders`
 * has two versions (main and release/1); with `version=all` the graph adds the edges of
 * release/1 (still one node per system). Shapes follow crates/graphit-mesh/src/model.rs: empty
 * optional fields are omitted, as serde skips them.
 */

export const SYSTEM = {
  code: PROJECT.code,
  broker: PROJECT.broker,
  gateway: '01JM1G4T3W4Y5Z6A7B8C9D0EFG',
  orders: '01JM2R1D2E3F4G5H6J7K8M9N0P',
  billing: '01JM3B1L2N3P4Q5R6S7T8V9W0X',
  inventory: '01JM4N1V2W3X4Y5Z6A7B8C9D0E',
  notifications: '01JM5T1F2G3H4J5K6M7N8P9Q0R',
  analytics: '01JM6A1N2L3Y4T5C6S7D8E9F0G',
  money: '01JM7M1N2Y3L4B5C6D7E8F9G0H',
  anon: 'anon:1',
  ordersDb: 'resource:postgres://orders-db',
  gatewayCache: 'resource:redis://local@01JM1G4T3W4Y5Z6A7B8C9D0EFG',
  search: 'resource:elasticsearch://search-1',
  stripe: 'external:api.stripe.com',
} as const

type Sys = { id: string; name: string; versions: string[]; aliases?: string[]; labels?: Record<string, string[]>; commit: string }

const SYSTEMS: Sys[] = [
  { id: SYSTEM.gateway, name: 'edge-gateway', versions: ['main'], aliases: ['gateway', 'api.acme.test'], labels: { role: ['edge'], team: ['platform'] }, commit: '4b1e09c2' },
  { id: SYSTEM.orders, name: 'orders', versions: ['main', 'release/1'], aliases: ['orders-svc', 'orders.internal'], labels: { role: ['api'], team: ['commerce'] }, commit: '9f1c3a7d' },
  { id: SYSTEM.billing, name: 'billing', versions: ['main'], aliases: ['billing.internal'], labels: { role: ['api'], team: ['payments'] }, commit: '2d7f81aa' },
  { id: SYSTEM.inventory, name: 'inventory', versions: ['main'], labels: { role: ['api'], team: ['commerce'] }, commit: 'c08e4415' },
  { id: SYSTEM.notifications, name: 'notifications', versions: ['main'], labels: { role: ['worker'], team: ['platform'] }, commit: '77a2be90' },
  { id: SYSTEM.analytics, name: 'analytics', versions: ['main'], labels: { role: ['worker'], team: ['data'] }, commit: 'e5d4c3b2' },
  { id: SYSTEM.money, name: 'money-lib', versions: ['main'], aliases: ['@acme/money'], labels: { role: ['library'], team: ['payments'] }, commit: '1a2b3c4d' },
  { id: SYSTEM.code, name: 'graphit-code', versions: ['simplify'], labels: { role: ['tool'] }, commit: 'c4924aa1' },
  { id: SYSTEM.broker, name: 'graphit-broker', versions: ['main'], labels: { role: ['api'] }, commit: '0b9d2e11' },
]

const ev = (path: string, start: number, span = 2): MeshEvidence => ({ path, start_line: start, end_line: start + span })

function item(kind: MeshKind, identity: string, role: MeshItem['role'], path: string, line: number, extra: Partial<MeshItem> = {}): MeshItem {
  return { kind, identity, role, attributes: {}, origin: 'extracted', confidence: 'high', evidence: [ev(path, line)], ...extra }
}

/** What each system version provides. Keyed by `<id>@<version>`. */
const INTERFACES: Record<string, MeshItem[]> = {
  [`${SYSTEM.gateway}@main`]: [item('http', 'GET /health', 'serves', 'src/routes/health.ts', 4, { attributes: { method: 'GET', path: '/health' } })],
  [`${SYSTEM.orders}@main`]: [
    item('http', 'GET /orders/{}', 'serves', 'src/http/orders.rs', 42, { version: '2.3.0', attributes: { method: 'GET', path: '/orders/{id}' } }),
    item('http', 'GET /orders/{}/items', 'serves', 'src/http/orders.rs', 77, { version: '2.3.0', attributes: { method: 'GET', path: '/orders/{id}/items' } }),
    item('http', 'GET /health', 'serves', 'src/http/health.rs', 8, { attributes: { method: 'GET', path: '/health' } }),
    item('graphql', 'query.order', 'serves', 'schema/orders.graphql', 3, { attributes: { operation: 'query', field: 'order' } }),
    item('topic', 'kafka:orders.created', 'publishes', 'src/events/publish.rs', 19, { attributes: { broker: 'kafka', topic: 'orders.created' } }),
    item('database', 'postgres:orders.orders', 'owns', 'migrations/0001_orders.sql', 1, { attributes: { engine: 'postgres', table: 'orders.orders' }, confidence: 'medium' }),
    item('resource', 'postgres://orders-db', 'owns', 'deploy/postgres.yaml', 3, { attributes: { engine: 'postgres', host: 'orders-db' } }),
  ],
  [`${SYSTEM.orders}@release/1`]: [
    item('http', 'GET /orders/{}', 'serves', 'src/http/orders.rs', 38, { version: '1.9.4', attributes: { method: 'GET', path: '/orders/{id}' } }),
    item('http', 'GET /health', 'serves', 'src/http/health.rs', 8, { attributes: { method: 'GET', path: '/health' } }),
    item('topic', 'kafka:orders.created', 'publishes', 'src/events/publish.rs', 15, { attributes: { broker: 'kafka', topic: 'orders.created' } }),
  ],
  [`${SYSTEM.billing}@main`]: [
    item('http', 'POST /invoices', 'serves', 'app/api/invoices.py', 21, { attributes: { method: 'POST', path: '/invoices' } }),
    item('http', 'GET /health', 'serves', 'app/api/health.py', 5, { attributes: { method: 'GET', path: '/health' } }),
    item('grpc', 'billing.v1.Billing/Charge', 'serves', 'proto/billing/v1/billing.proto', 12, { version: 'v1', attributes: { service: 'billing.v1.Billing', rpc: 'Charge' } }),
  ],
  [`${SYSTEM.inventory}@main`]: [
    item('grpc', 'inventory.Stock/Check', 'serves', 'proto/stock.proto', 9, { attributes: { service: 'inventory.Stock', rpc: 'Check' } }),
    item('http', 'GET /health', 'serves', 'cmd/server/health.go', 14, { attributes: { method: 'GET', path: '/health' } }),
    item('database', 'postgres:inventory.stock', 'owns', 'db/migrations/0003_stock.up.sql', 1, { attributes: { engine: 'postgres', table: 'inventory.stock' } }),
  ],
  [`${SYSTEM.notifications}@main`]: [],
  [`${SYSTEM.analytics}@main`]: [],
  [`${SYSTEM.money}@main`]: [
    item('package', 'npm:@acme/money', 'exports', 'package.json', 2, { version: '2.4.1', attributes: { ecosystem: 'npm', package: '@acme/money' } }),
  ],
  [`${SYSTEM.code}@simplify`]: [
    item('http', 'GET /api/mesh', 'serves', 'crates/graphit-app/src/source_server/local_ui.rs', 210, { attributes: { method: 'GET', path: '/api/mesh' }, origin: 'declared', confidence: 'medium', note: 'Declared in .graphit/mesh.yaml' }),
  ],
  [`${SYSTEM.broker}@main`]: [
    item('http', 'GET /v1/mesh', 'serves', 'crates/broker-api/src/mesh.rs', 31, { attributes: { method: 'GET', path: '/v1/mesh' } }),
    item('http', 'PUT /v1/mesh/projects/{}', 'serves', 'crates/broker-api/src/mesh.rs', 58, { attributes: { method: 'PUT', path: '/v1/mesh/projects/{project_id}' } }),
  ],
}

/** An edge end; an anonymous system's version is "". */
const end = (system: string, version = 'main') => ({ system, version: system.startsWith('anon:') ? '' : version })

type Extra = { role: MeshItem['role']; confidence: MeshItem['confidence'] }
type EdgeSeed = Omit<MeshEdge, 'origins' | 'evidence' | 'candidates'> & Partial<Pick<MeshEdge, 'origins' | 'evidence' | 'candidates'>> & Partial<Extra>
type SeedEdge = MeshEdge & Extra

function edge(seed: EdgeSeed): SeedEdge {
  return { origins: ['extracted'], evidence: [], candidates: [], role: 'calls', confidence: 'high', ...seed }
}

/** Edges between default versions. */
const DEFAULT_EDGES = [
  edge({ id: 'e01', kind: 'http', identity: 'GET /orders/{}', from: end(SYSTEM.gateway), to: end(SYSTEM.orders), status: 'resolved', version: '^2', evidence: [ev('src/proxy/orders.ts', 12), ev('src/proxy/orders.ts', 40)] }),
  edge({ id: 'e02', kind: 'http', identity: 'POST /invoices', from: end(SYSTEM.gateway), to: end(SYSTEM.billing), status: 'resolved', evidence: [ev('src/proxy/billing.ts', 18)] }),
  edge({
    id: 'e03',
    kind: 'http',
    identity: 'GET /health',
    from: end(SYSTEM.gateway),
    to: end(SYSTEM.orders),
    status: 'ambiguous',
    candidates: [end(SYSTEM.orders), end(SYSTEM.billing), end(SYSTEM.inventory)],
    evidence: [ev('src/health/probe.ts', 7)],
    confidence: 'low',
  }),
  edge({ id: 'e04', kind: 'grpc', identity: 'billing.v1.Billing/Charge', from: end(SYSTEM.orders), to: end(SYSTEM.billing), status: 'resolved', version: 'v1', evidence: [ev('src/clients/billing.rs', 23)] }),
  edge({ id: 'e05', kind: 'grpc', identity: 'inventory.Stock/Reserve', from: end(SYSTEM.orders), to: end(SYSTEM.inventory), status: 'drift', evidence: [ev('src/clients/stock.rs', 31)] }),
  edge({ id: 'e06', kind: 'package', identity: 'npm:@acme/money', from: end(SYSTEM.billing), to: end(SYSTEM.money), status: 'resolved', version: '^2.1', role: 'links', evidence: [ev('package.json', 14, 0)] }),
  edge({ id: 'e07', kind: 'package', identity: 'npm:@acme/money', from: end(SYSTEM.gateway), to: end(SYSTEM.money), status: 'drift', version: '^1.4', role: 'links', evidence: [ev('package.json', 21, 0)] }),
  edge({ id: 'e08', kind: 'topic', identity: 'kafka:orders.created', from: end(SYSTEM.notifications), to: end(SYSTEM.orders), status: 'resolved', role: 'subscribes', evidence: [ev('src/consumers/orders.kt', 27)] }),
  edge({ id: 'e09', kind: 'topic', identity: 'kafka:orders.created', from: end(SYSTEM.analytics), to: end(SYSTEM.orders), status: 'resolved', role: 'subscribes', evidence: [ev('pipelines/orders.py', 11)] }),
  edge({ id: 'e10', kind: 'topic', identity: 'rabbitmq:payments.settled', from: end(SYSTEM.analytics), to: null, status: 'unresolved', role: 'subscribes', evidence: [ev('pipelines/payments.py', 9)], confidence: 'medium' }),
  edge({ id: 'e11', kind: 'database', identity: 'postgres:inventory.stock', from: end(SYSTEM.analytics), to: end(SYSTEM.inventory), status: 'resolved', role: 'reads', evidence: [ev('pipelines/stock.sql', 1, 6)] }),
  edge({ id: 'e12', kind: 'http', identity: 'POST /v1/charges', from: end(SYSTEM.billing), to: end(SYSTEM.stripe, ''), status: 'external', target: 'api.stripe.com', evidence: [ev('app/payments/stripe.py', 44)] }),
  edge({ id: 'e13', kind: 'http', identity: 'POST /send', from: end(SYSTEM.notifications), to: null, status: 'unresolved', target: 'mailer', origins: ['declared'], evidence: [ev('.graphit/mesh.yaml', 6, 3)], confidence: 'medium' }),
  edge({ id: 'e14', kind: 'graphql', identity: 'query.customer', from: end(SYSTEM.analytics), to: end(SYSTEM.anon), status: 'resolved' }),
  edge({ id: 'e15', kind: 'http', identity: 'GET /orders/{}', from: end(SYSTEM.anon), to: end(SYSTEM.orders), status: 'resolved' }),
  edge({ id: 'e16', kind: 'graphql', identity: 'query.order', from: end(SYSTEM.gateway), to: end(SYSTEM.orders), status: 'resolved', evidence: [ev('src/graphql/orders.ts', 5)] }),
  edge({ id: 'e17', kind: 'http', identity: 'GET /v1/mesh', from: end(SYSTEM.code, 'simplify'), to: end(SYSTEM.broker), status: 'resolved', origins: ['extracted', 'agent'], evidence: [ev('crates/graphit-app/src/broker_client/mesh.rs', 54)] }),
  edge({ id: 'e18', kind: 'http', identity: 'PUT /v1/mesh/projects/{}', from: end(SYSTEM.code, 'simplify'), to: end(SYSTEM.broker), status: 'resolved', evidence: [ev('crates/graphit-app/src/broker_client/mesh.rs', 88)] }),
  edge({ id: 'e19', kind: 'package', identity: 'cargo:serde', from: end(SYSTEM.code, 'simplify'), to: null, status: 'external', role: 'links', version: '1.0.219', evidence: [ev('Cargo.toml', 61, 0)] }),
  edge({ id: 'e20', kind: 'database', identity: 'postgres:orders.orders', from: end(SYSTEM.billing), to: end(SYSTEM.orders), status: 'resolved', role: 'reads', evidence: [ev('app/reports/orders.sql', 3, 4)], confidence: 'medium' }),
  edge({ id: 'e24', kind: 'resource', identity: 'postgres://orders-db/orders', from: end(SYSTEM.orders), to: end(SYSTEM.ordersDb, ''), status: 'resolved', role: 'uses', evidence: [ev('src/db.rs', 12), ev('config/default.toml', 4, 0)] }),
  edge({ id: 'e25', kind: 'resource', identity: 'postgres://orders-db/orders', from: end(SYSTEM.billing), to: end(SYSTEM.ordersDb, ''), status: 'resolved', role: 'uses', evidence: [ev('app/settings.py', 31, 0)] }),
  edge({ id: 'e26', kind: 'resource', identity: 'redis://local', from: end(SYSTEM.gateway), to: end(SYSTEM.gatewayCache, ''), status: 'resolved', role: 'uses', evidence: [ev('src/cache.ts', 6)] }),
  edge({ id: 'e27', kind: 'resource', identity: 'elasticsearch://search-1/orders', from: end(SYSTEM.analytics), to: end(SYSTEM.search, ''), status: 'resolved', role: 'uses', evidence: [ev('pipelines/search.py', 18)] }),
]

/** Edges that exist only when every version is shown (`orders@release/1` as a consumer and provider). */
const RELEASE_EDGES = [
  edge({ id: 'e21', kind: 'grpc', identity: 'inventory.Stock/Reserve', from: end(SYSTEM.orders, 'release/1'), to: end(SYSTEM.inventory), status: 'drift', evidence: [ev('src/clients/stock.rs', 27)] }),
  edge({ id: 'e22', kind: 'grpc', identity: 'billing.v1.Billing/Charge', from: end(SYSTEM.orders, 'release/1'), to: end(SYSTEM.billing), status: 'resolved', version: 'v1', evidence: [ev('src/clients/billing.rs', 19)] }),
  edge({ id: 'e23', kind: 'topic', identity: 'kafka:orders.created', from: end(SYSTEM.analytics), to: end(SYSTEM.orders, 'release/1'), status: 'resolved', role: 'subscribes', evidence: [ev('pipelines/orders_legacy.py', 8)] }),
]

const strip = ({ role: _r, confidence: _c, ...e }: SeedEdge): MeshEdge => e

const allEdges = (): SeedEdge[] => [...DEFAULT_EDGES, ...RELEASE_EDGES]

function node(sys: Sys): MeshSystem {
  const v = sys.versions[0]!
  return {
    id: sys.id,
    node: 'project',
    name: sys.name,
    anonymous: false,
    version: v,
    versions: sys.versions,
    aliases: sys.aliases ?? [],
    labels: sys.labels ?? {},
    interfaces: INTERFACES[`${sys.id}@${v}`]?.length ?? 0,
    dependencies: allEdges().filter((e) => e.from.system === sys.id && e.from.version === v).length,
    updated_at: new Date(at(30 + sys.name.length * 7)).toISOString(),
  }
}

const ANON: MeshSystem = { id: SYSTEM.anon, node: 'project', name: null, anonymous: true, version: null, versions: [], aliases: [], labels: {}, interfaces: 0, dependencies: 0 }

/** Resources and outside hosts: named after their identity, without versions or a document. */
const synthetic = (id: string, node: 'resource' | 'external', name: string, labels: Record<string, string[]> = {}): MeshSystem => ({
  id,
  node,
  name,
  anonymous: false,
  version: null,
  versions: [],
  aliases: [],
  labels,
  interfaces: 0,
  dependencies: 0,
})

const PROVIDED: MeshSystem[] = [
  synthetic(SYSTEM.ordersDb, 'resource', 'postgres://orders-db', { engine: ['postgres'], owner: [SYSTEM.orders] }),
  synthetic(SYSTEM.gatewayCache, 'resource', 'redis://local', { engine: ['redis'], local_to: [SYSTEM.gateway] }),
  synthetic(SYSTEM.search, 'resource', 'elasticsearch://search-1', { engine: ['elasticsearch'] }),
  synthetic(SYSTEM.stripe, 'external', 'api.stripe.com'),
]

const nodeOf = (id: string): MeshSystem => {
  const sys = SYSTEMS.find((s) => s.id === id)
  return sys ? node(sys) : (PROVIDED.find((p) => p.id === id) ?? ANON)
}

export type MeshScopeName = 'local' | 'broker'

/** One node per system in both modes; `all` adds the edges of non-default versions. */
export function meshGraphFixture(version: 'default' | 'all', kind?: string, scope: MeshScopeName = 'local') {
  const edges = (version === 'all' ? allEdges() : DEFAULT_EDGES).filter((e) => !kind || e.kind === kind).map(strip)
  return { format: 'graphit.mesh.graph/v1', scope, systems: [...SYSTEMS.map(node), ANON, ...PROVIDED], edges }
}

/** One system at a version (its default when omitted), or undefined. */
export function meshSystemFixture(project: string, version?: string | null) {
  const sys = SYSTEMS.find((s) => s.id === project)
  if (!sys) return undefined
  const v = version || sys.versions[0]!
  if (!sys.versions.includes(v)) return undefined
  const same = (endpoint: { system: string; version: string } | null) => endpoint?.system === sys.id && endpoint.version === v
  const outbound = allEdges().filter((e) => same(e.from))
  const inbound = allEdges().filter((e) => same(e.to))
  const dependencies: MeshItem[] = outbound.map((e) => ({
    kind: e.kind,
    identity: e.identity,
    role: e.role,
    ...(e.version ? { version: e.version } : {}),
    attributes: {},
    // A declaration names its provider; the code's host goes in the attributes.
    ...(e.origins.includes('declared') && e.target ? { target: { project: e.target } } : {}),
    origin: e.origins.includes('declared') ? 'declared' : e.origins.includes('agent') ? 'agent' : 'extracted',
    confidence: e.confidence,
    evidence: e.evidence,
    ...(e.origins.includes('declared') ? { note: 'mailer base URL comes from MAILER_URL' } : {}),
  }))
  return {
    format: 'graphit.mesh.system/v1',
    scope: 'local',
    system: node(sys),
    document: {
      format: 'graphit.mesh/v1',
      project: { id: sys.id, name: sys.name },
      version: v,
      commit: sys.commit,
      generated_at: new Date(at(12)).toISOString(),
      digest: `${sys.commit}${'0'.repeat(56)}`,
      aliases: sys.aliases ?? [],
      interfaces: INTERFACES[`${sys.id}@${v}`] ?? [],
      dependencies,
    },
    inbound: inbound.map(strip),
    outbound: outbound.map(strip),
  }
}

type ImpactSource = { edges: MeshEdge[]; node: (system: string) => MeshSystem; has: (system: string) => boolean }
const smallMesh: ImpactSource = { edges: allEdges().map(strip), node: nodeOf, has: (id) => id === SYSTEM.anon || SYSTEMS.some((s) => s.id === id) || PROVIDED.some((p) => p.id === id) }

/**
 * Systems reached from an interface through consumer edges, nearest first, one entry per system.
 * `path` lists the edge ids from the interface to the system.
 */
export function meshImpactFixture(project: string, version: string, kind: MeshKind, identity: string, depth: number, mesh: ImpactSource = smallMesh) {
  const seen = new Set([project])
  const hits: Array<{ system: MeshSystem; depth: number; path: string[] }> = []
  let frontier: Array<{ system: string; version: string | null; path: string[] }> = [{ system: project, version, path: [] }]
  for (let d = 1; d <= depth && frontier.length; d++) {
    const next: typeof frontier = []
    for (const at of frontier) {
      // The first step follows the interface at its version; later steps any consumer edge.
      const consumers = mesh.edges.filter(
        (e) => e.to?.system === at.system && e.status !== 'drift' && e.status !== 'external' && (d > 1 || (e.to.version === at.version && e.kind === kind && (!identity || e.identity === identity))),
      )
      for (const e of consumers) {
        if (seen.has(e.from.system)) continue
        seen.add(e.from.system)
        const hit = { system: mesh.node(e.from.system), depth: d, path: [...at.path, e.id] }
        hits.push(hit)
        next.push({ system: e.from.system, version: null, path: hit.path })
      }
    }
    frontier = next
  }
  const onPath = new Set(hits.flatMap((hit) => hit.path))
  const edges = mesh.edges.filter((e) => onPath.has(e.id))
  return { format: 'graphit.mesh.impact/v1', scope: 'local', origin: { system: project, version }, kind, identity, systems: hits, edges }
}

/** Kinds an outage travels along, and how: synchronous ones take the consumer down, topics degrade it. */
const CARRIES: Record<MeshKind, 'down' | 'degraded' | null> = {
  http: 'down',
  grpc: 'down',
  graphql: 'down',
  database: 'down',
  resource: 'down',
  topic: 'degraded',
  package: null,
}

/**
 * Systems affected if `system` goes down, as crates/graphit-mesh/src/analysis.rs computes them:
 * a breadth-first walk against the edges, once through synchronous edges only (`down`) and once
 * through any carrying edge (else `degraded`). Unresolved edges and packages carry nothing.
 */
export function meshOutageFixture(system: string, depth: number, mesh: ImpactSource = smallMesh) {
  if (!mesh.has(system)) return undefined
  const live = mesh.edges.filter((e) => e.status !== 'unresolved')
  const pointsTo = (e: MeshEdge, id: string) => e.to?.system === id || e.candidates.some((c) => c.system === id)
  const walk = (follow: (e: MeshEdge) => boolean) => {
    const reached = new Map<string, { depth: number; path: string[] }>()
    let frontier: Array<{ id: string; path: string[] }> = [{ id: system, path: [] }]
    for (let d = 1; d <= depth && frontier.length; d++) {
      const next: typeof frontier = []
      for (const at of frontier) {
        for (const e of live) {
          if (!pointsTo(e, at.id) || !follow(e) || e.from.system === system || reached.has(e.from.system)) continue
          const path = [...at.path, e.id]
          reached.set(e.from.system, { depth: d, path })
          next.push({ id: e.from.system, path })
        }
      }
      frontier = next
    }
    return reached
  }
  const down = walk((e) => CARRIES[e.kind] === 'down')
  const any = walk((e) => CARRIES[e.kind] !== null)
  const systems = [...any.entries()]
    .map(([id, reach]) => {
      const hard = down.get(id)
      return { system: mesh.node(id), effect: hard ? ('down' as const) : ('degraded' as const), ...(hard ?? reach) }
    })
    .sort((a, b) => (a.effect === b.effect ? 0 : a.effect === 'down' ? -1 : 1) || a.depth - b.depth || a.system.id.localeCompare(b.system.id))
  const onPath = new Set(systems.flatMap((hit) => hit.path))
  return { format: 'graphit.mesh.outage/v1', scope: 'local', origin: mesh.node(system), systems, edges: mesh.edges.filter((e) => onPath.has(e.id)) }
}

/**
 * A synthetic mesh of `size` systems (the "large" mock scenario), to review layout and drawing
 * at scale. Deterministic: each system consumes one or two earlier ones.
 */
export function meshLargeGraphFixture(size = 2500) {
  let seed = 42
  const random = () => ((seed = (seed * 1664525 + 1013904223) % 2 ** 32) / 2 ** 32)
  const statuses = ['resolved', 'resolved', 'resolved', 'resolved', 'ambiguous', 'drift', 'external', 'unresolved'] as const
  const plain = (i: number) => `L${String(i).padStart(5, '0')}`
  const id = (i: number) => (i % 97 === 13 ? `anon:${i}` : plain(i))
  const systems: MeshSystem[] = Array.from({ length: size }, (_, i) => ({
    id: i % 97 === 13 ? `anon:${i}` : id(i),
    node: 'project' as const,
    name: i % 97 === 13 ? null : `svc-${i}`,
    anonymous: i % 97 === 13,
    version: i % 97 === 13 ? null : 'main',
    versions: i % 97 === 13 ? [] : ['main'],
    aliases: [],
    labels: (i % 97 === 13 ? {} : { team: [`team-${i % 23}`] }) as Record<string, string[]>,
    interfaces: 0,
    dependencies: 0,
  }))
  const edges: MeshEdge[] = []
  for (let i = 1; i < size; i++) {
    for (let j = 0; j < 1 + (i % 2); j++) {
      const kind = MESH_KIND_ORDER[Math.floor(random() * MESH_KIND_ORDER.length)]!
      const status = statuses[Math.floor(random() * statuses.length)]!
      const provider = Math.floor(random() * i)
      const outside = status === 'external' || status === 'unresolved'
      edges.push({
        id: `l${i}-${j}`,
        kind,
        identity: `${kind === 'http' ? 'GET /' : `${kind}:`}${plain(provider).toLowerCase()}/${j}`,
        from: { system: id(i), version: systems[i]!.version ?? '' },
        to: outside ? null : { system: id(provider), version: systems[provider]!.version ?? '' },
        status,
        origins: ['extracted'],
        evidence: systems[i]!.anonymous ? [] : [ev(`src/clients/${kind}.ts`, 10 + j)],
        ...(outside && !systems[i]!.anonymous ? { target: `${kind}-target-${provider % 40}` } : {}),
        candidates: status === 'ambiguous' ? [{ system: id(provider), version: 'main' }, { system: id(Math.floor(provider / 2)), version: 'main' }] : [],
      })
    }
  }
  return { format: 'graphit.mesh.graph/v1', scope: 'broker', systems, edges }
}

const MESH_KIND_ORDER: MeshKind[] = ['http', 'grpc', 'graphql', 'topic', 'package', 'database']

/** The large mesh as an impact source. */
export function meshLargeImpactSource(): ImpactSource {
  const graph = meshLargeGraphFixture()
  const nodes = new Map(graph.systems.map((s) => [s.id, s]))
  return { edges: graph.edges, node: (system) => nodes.get(system) ?? ANON, has: (system) => nodes.has(system) }
}

/** A system document derived from the large graph's edges. */
export function meshLargeSystemFixture(project: string) {
  const graph = meshLargeGraphFixture()
  const system = graph.systems.find((s) => s.id === project)
  if (!system || system.anonymous) return undefined
  const inbound = graph.edges.filter((e) => e.to?.system === project)
  const outbound = graph.edges.filter((e) => e.from.system === project)
  const asItem = (e: MeshEdge, role: MeshItem['role']): MeshItem => ({ kind: e.kind, identity: e.identity, role, attributes: {}, origin: 'extracted', confidence: 'high', evidence: e.evidence })
  const interfaces = [...new Map(inbound.map((e) => [`${e.kind}:${e.identity}`, asItem(e, 'serves')])).values()]
  return {
    format: 'graphit.mesh.system/v1',
    scope: 'broker',
    system,
    document: {
      format: 'graphit.mesh/v1',
      project: { id: system.id, name: system.name },
      version: 'main',
      generated_at: new Date(at(5)).toISOString(),
      digest: '0'.repeat(64),
      aliases: [],
      interfaces,
      dependencies: outbound.map((e) => asItem(e, 'calls')),
    },
    inbound,
    outbound,
  }
}

/** A project version's `.graphit/mesh.yaml`, keyed by `<id>@<version>`. */
export type MeshDeclarationsSeed = Record<string, { name: string; aliases: string[]; provides: MeshDeclared[]; consumes: MeshDeclared[]; ignore: MeshIgnore[] }>

/** The declarations the mock daemon starts with; save and delete change a copy. */
export function meshDeclarationsSeed(): MeshDeclarationsSeed {
  return {
    [`${SYSTEM.orders}@main`]: {
      name: 'orders',
      aliases: ['orders-svc', 'orders.internal'],
      provides: [{ kind: 'topic', identity: 'kafka:orders.created', origin: 'declared', evidence: [], note: 'published by the outbox relay, not by this code' }],
      consumes: [],
      ignore: [{ kind: 'database', identity: 'sql:tmp_*' }],
    },
    [`${SYSTEM.notifications}@main`]: {
      name: 'notifications',
      aliases: [],
      provides: [],
      consumes: [{ kind: 'http', identity: 'POST /send', target: { project: 'mailer' }, origin: 'declared', evidence: [{ path: 'src/mail/client.kt', line: 22 }], note: 'mailer base URL comes from MAILER_URL' }],
      ignore: [],
    },
    [`${SYSTEM.code}@simplify`]: {
      name: 'graphit-code',
      aliases: [],
      provides: [{ kind: 'http', identity: 'GET /api/mesh', origin: 'declared', evidence: [], note: 'Declared in .graphit/mesh.yaml' }],
      consumes: [{ kind: 'http', identity: 'GET /v1/mesh', target: { project: 'graphit-broker' }, origin: 'agent', evidence: [{ path: 'crates/graphit-app/src/broker_client/mesh.rs', line: 54 }] }],
      ignore: [],
    },
  }
}
