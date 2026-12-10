import type { EdgeStatus, MeshEdge, MeshEntry, MeshEvidence, MeshExternal, MeshFile, MeshFileEvidence, MeshItem, MeshKind, MeshRole, MeshSystem, MeshTarget } from '@/api/mesh'
import { PROJECT, at } from './ids'

/*
 * A small service mesh kept, as Graphit keeps it, in each project's `.graphit/mesh.yaml`: ten
 * local projects (one, `reports`, with an empty mesh file), one project other systems point at
 * whose mesh is not here (`mailer`), one system the caller cannot see (`anon:1`), three resources
 * (the orders Postgres server, a Redis local to the gateway, a search cluster) and one system
 * outside Graphit (Stripe). `orders` has two versions (main and release/1); with `version=all`
 * the graph adds the edges of release/1 (still one node per system). The graph is resolved from
 * the files the way crates/graphit-mesh/src/resolve.rs does it, so edits made through the mock
 * API show in the graph. Shapes follow model.rs and file.rs: empty optional fields are omitted.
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
  reports: '01JM9REP0RTS6T7V8W9X0Y1Z2A',
  /** A Graphit project not installed here: only `notifications` points at it. */
  mailer: '01JM8MA1LER5S6T7V8W9X0Y1Z2',
  anon: 'anon:1',
  ordersDb: 'resource:postgres://orders-db',
  gatewayCache: 'resource:redis://local@01JM1G4T3W4Y5Z6A7B8C9D0EFG',
  search: 'resource:elasticsearch://search-1',
  stripe: 'external:stripe',
} as const

/** A project installed on this machine. */
export type MeshProject = { id: string; name: string; versions: string[]; commit: string }

export const MESH_PROJECTS: MeshProject[] = [
  { id: SYSTEM.gateway, name: 'edge-gateway', versions: ['main'], commit: '4b1e09c2' },
  { id: SYSTEM.orders, name: 'orders', versions: ['main', 'release/1'], commit: '9f1c3a7d' },
  { id: SYSTEM.billing, name: 'billing', versions: ['main'], commit: '2d7f81aa' },
  { id: SYSTEM.inventory, name: 'inventory', versions: ['main'], commit: 'c08e4415' },
  { id: SYSTEM.notifications, name: 'notifications', versions: ['main'], commit: '77a2be90' },
  { id: SYSTEM.analytics, name: 'analytics', versions: ['main'], commit: 'e5d4c3b2' },
  { id: SYSTEM.money, name: 'money-lib', versions: ['main'], commit: '1a2b3c4d' },
  { id: SYSTEM.code, name: 'graphit-code', versions: ['simplify'], commit: 'c4924aa1' },
  { id: SYSTEM.broker, name: 'graphit-broker', versions: ['main'], commit: '0b9d2e11' },
  { id: SYSTEM.reports, name: 'reports', versions: ['main'], commit: '5e6f7a8b' },
]

// ── Identities ───────────────────────────────────────────────────────────────

const ENGINES: Record<string, string> = { postgresql: 'postgres', pg: 'postgres', mongo: 'mongodb', rediss: 'redis', amqp: 'rabbitmq', elastic: 'elasticsearch' }
const LOCAL_HOSTS = new Set(['localhost', '127.0.0.1', '0.0.0.0', '::1', 'local', 'db', 'database', 'cache', 'postgres', 'redis', 'mysql', 'mongodb'])

/** `engine://host[/name]` from a connection URL, as the daemon stores a resource (credentials and port dropped), or undefined. */
export function resourceIdentity(text: string): string | undefined {
  const match = /^([a-z][a-z0-9+]*):\/\/(?:[^@/\s]*@)?([^/:\s?]+)(?::\d+)?(?:\/([^?\s]*))?/i.exec(text.trim())
  if (!match) return undefined
  const scheme = match[1]!.toLowerCase().split('+')[0]!
  const engine = ENGINES[scheme] ?? scheme
  const rawHost = match[2]!.toLowerCase()
  const host = LOCAL_HOSTS.has(rawHost) ? 'local' : rawHost
  const name = (match[3] ?? '').replace(/^\/+|\/+$/g, '').toLowerCase()
  return name && !/^\d+$/.test(name) ? `${engine}://${host}/${name}` : `${engine}://${host}`
}

/** An identity as the mesh stores it, so the same interface written two ways is one entry. */
export function normaliseIdentity(kind: MeshKind, identity: string): string {
  const text = identity.trim()
  if (kind === 'http') {
    const [method, ...rest] = text.split(/\s+/)
    const path = rest.length ? rest.join('') : method!
    const verb = rest.length ? method!.toUpperCase() : '*'
    return `${verb} ${path.replace(/\{[^}]*\}|:[A-Za-z_][A-Za-z0-9_]*/g, '{}')}`
  }
  if (kind === 'resource') return resourceIdentity(text) ?? text.toLowerCase()
  return text
}

/** Whether a dependency's identity is what an interface offers (an owner names the server, or one database on it). */
function matches(kind: MeshKind, dependency: string, iface: string): boolean {
  if (dependency === iface) return true
  return kind === 'resource' && dependency.startsWith(`${iface}/`)
}

/** The node a resource dependency reaches: its server, or, on a local host, the resource as that system names it. */
export function resourceNode(system: string, identity: string): string | undefined {
  const parsed = /^([^:]+):\/\/([^/]+)/.exec(identity)
  if (!parsed) return undefined
  return parsed[2] === 'local' ? `resource:${identity}@${system}` : `resource:${parsed[1]}://${parsed[2]}`
}

const INTERFACE_ROLES: MeshRole[] = ['serves', 'publishes', 'owns', 'exports']
export const isInterfaceRole = (role: MeshRole) => INTERFACE_ROLES.includes(role)

export function defaultRole(side: 'provides' | 'consumes', kind: MeshKind): MeshRole {
  if (side === 'provides') return ({ http: 'serves', grpc: 'serves', graphql: 'serves', topic: 'publishes', package: 'exports', database: 'owns', resource: 'owns' } as const)[kind]
  return ({ http: 'calls', grpc: 'calls', graphql: 'calls', topic: 'subscribes', package: 'links', database: 'reads', resource: 'uses' } as const)[kind]
}

export function targetNodeOf(target: MeshTarget | undefined): string | undefined {
  return target?.project ?? (target?.external ? `external:${target.external}` : undefined)
}

// ── The mesh files ───────────────────────────────────────────────────────────

const fev = (path: string, line: number, span = 2): MeshFileEvidence => ({ path, line, end_line: line + span })
const provide = (kind: MeshKind, identity: string, path: string, line: number, extra: Partial<MeshEntry> = {}): MeshEntry => ({ kind, identity, origin: 'agent', evidence: [fev(path, line)], ...extra })
const project = (id: string, name: string, version?: string): MeshTarget => ({ project: id, name, ...(version ? { version } : {}) })

type Seed = { description?: string; aliases?: string[]; provides?: MeshEntry[]; consumes?: Array<[id: string, entry: MeshEntry]>; externals?: MeshExternal[] }

/** Each project version's mesh file, keyed by `<id>@<version>`; each consumed entry with the readable id of its edge. */
const SEEDS: Record<string, Seed> = {
  [`${SYSTEM.gateway}@main`]: {
    description: 'Public entry point: routes and caches API traffic.',
    aliases: ['gateway', 'api.acme.test'],
    provides: [provide('http', 'GET /health', 'src/routes/health.ts', 4)],
    consumes: [
      ['e01', { kind: 'http', identity: 'GET /orders/{}', version: '^2', target: project(SYSTEM.orders, 'orders'), origin: 'agent', evidence: [fev('src/proxy/orders.ts', 12), fev('src/proxy/orders.ts', 40)] }],
      ['e02', { kind: 'http', identity: 'POST /invoices', target: project(SYSTEM.billing, 'billing'), origin: 'agent', evidence: [fev('src/proxy/billing.ts', 18)] }],
      ['e03', { kind: 'http', identity: 'GET /health', target: project(SYSTEM.orders, 'orders'), origin: 'agent', evidence: [fev('src/health/probe.ts', 7)] }],
      ['e07', { kind: 'package', identity: 'npm:@acme/currency', version: '^1.4', target: project(SYSTEM.money, 'money-lib'), origin: 'agent', evidence: [fev('package.json', 21, 0)], note: 'money-lib renamed it to @acme/money' }],
      ['e16', { kind: 'graphql', identity: 'query.order', target: project(SYSTEM.orders, 'orders'), origin: 'agent', evidence: [fev('src/graphql/orders.ts', 5)] }],
      ['e26', { kind: 'resource', identity: 'redis://local', origin: 'agent', evidence: [fev('src/cache.ts', 6)] }],
    ],
  },
  [`${SYSTEM.orders}@main`]: {
    description: 'Takes, tracks and fulfils orders.',
    aliases: ['orders-svc', 'orders.internal'],
    provides: [
      provide('http', 'GET /orders/{}', 'src/http/orders.rs', 42, { version: '2.3.0' }),
      provide('http', 'GET /orders/{}/items', 'src/http/orders.rs', 77, { version: '2.3.0' }),
      provide('http', 'GET /health', 'src/http/health.rs', 8),
      provide('graphql', 'query.order', 'schema/orders.graphql', 3),
      provide('topic', 'kafka:orders.created', 'src/events/publish.rs', 19, { note: 'published by the outbox relay' }),
      provide('database', 'postgres:orders.orders', 'migrations/0001_orders.sql', 1),
      provide('resource', 'postgres://orders-db', 'deploy/postgres.yaml', 3),
    ],
    consumes: [
      ['e04', { kind: 'grpc', identity: 'billing.v1.Billing/Charge', version: 'v1', target: project(SYSTEM.billing, 'billing'), origin: 'agent', evidence: [fev('src/clients/billing.rs', 23)] }],
      ['e05', { kind: 'grpc', identity: 'inventory.Stock/Reserve', target: project(SYSTEM.inventory, 'inventory'), origin: 'agent', evidence: [fev('src/clients/stock.rs', 31)] }],
      ['e24', { kind: 'resource', identity: 'postgres://orders-db/orders', origin: 'agent', evidence: [fev('src/db.rs', 12), fev('config/default.toml', 4, 0)] }],
    ],
  },
  [`${SYSTEM.orders}@release/1`]: {
    description: 'Takes, tracks and fulfils orders.',
    aliases: ['orders-svc'],
    provides: [
      provide('http', 'GET /orders/{}', 'src/http/orders.rs', 38, { version: '1.9.4' }),
      provide('http', 'GET /health', 'src/http/health.rs', 8),
      provide('topic', 'kafka:orders.created', 'src/events/publish.rs', 15),
    ],
    consumes: [
      ['e21', { kind: 'grpc', identity: 'inventory.Stock/Reserve', target: project(SYSTEM.inventory, 'inventory'), origin: 'agent', evidence: [fev('src/clients/stock.rs', 27)] }],
      ['e22', { kind: 'grpc', identity: 'billing.v1.Billing/Charge', version: 'v1', target: project(SYSTEM.billing, 'billing'), origin: 'agent', evidence: [fev('src/clients/billing.rs', 19)] }],
    ],
  },
  [`${SYSTEM.billing}@main`]: {
    description: 'Invoices customers and charges cards.',
    aliases: ['billing.internal'],
    provides: [
      provide('http', 'POST /invoices', 'app/api/invoices.py', 21),
      provide('http', 'GET /health', 'app/api/health.py', 5),
      provide('grpc', 'billing.v1.Billing/Charge', 'proto/billing/v1/billing.proto', 12, { version: 'v1' }),
    ],
    consumes: [
      ['e06', { kind: 'package', identity: 'npm:@acme/money', version: '^2.1', target: project(SYSTEM.money, 'money-lib'), origin: 'agent', evidence: [fev('package.json', 14, 0)] }],
      ['e12', { kind: 'http', identity: 'POST /v1/charges', target: { external: 'stripe' }, origin: 'agent', evidence: [fev('app/payments/stripe.py', 44)] }],
      ['e20', { kind: 'database', identity: 'postgres:orders.orders', target: project(SYSTEM.orders, 'orders'), origin: 'agent', evidence: [fev('app/reports/orders.sql', 3, 4)] }],
      ['e25', { kind: 'resource', identity: 'postgres://orders-db/orders', origin: 'agent', evidence: [fev('app/settings.py', 31, 0)] }],
    ],
    externals: [{ id: 'stripe', name: 'Stripe', aliases: ['api.stripe.com'], note: 'Card payments and refunds.' }],
  },
  [`${SYSTEM.inventory}@main`]: {
    provides: [
      provide('grpc', 'inventory.Stock/Check', 'proto/stock.proto', 9),
      provide('http', 'GET /health', 'cmd/server/health.go', 14),
      provide('database', 'postgres:inventory.stock', 'db/migrations/0003_stock.up.sql', 1),
    ],
  },
  [`${SYSTEM.notifications}@main`]: {
    consumes: [
      ['e08', { kind: 'topic', identity: 'kafka:orders.created', target: project(SYSTEM.orders, 'orders'), origin: 'agent', evidence: [fev('src/consumers/orders.kt', 27)] }],
      [
        'e13',
        { kind: 'http', identity: 'POST /send', target: project(SYSTEM.mailer, 'mailer'), origin: 'person', evidence: [fev('src/mail/client.kt', 22)], note: 'mailer base URL comes from MAILER_URL' },
      ],
    ],
  },
  [`${SYSTEM.analytics}@main`]: {
    consumes: [
      ['e09', { kind: 'topic', identity: 'kafka:orders.created', target: project(SYSTEM.orders, 'orders'), origin: 'agent', evidence: [fev('pipelines/orders.py', 11)] }],
      ['e10', { kind: 'topic', identity: 'rabbitmq:payments.settled', origin: 'agent', evidence: [fev('pipelines/payments.py', 9)], note: 'no one has said who publishes it yet' }],
      ['e11', { kind: 'database', identity: 'postgres:inventory.stock', target: project(SYSTEM.inventory, 'inventory'), origin: 'agent', evidence: [fev('pipelines/stock.sql', 1, 6)] }],
      ['e27', { kind: 'resource', identity: 'elasticsearch://search-1/orders', origin: 'agent', evidence: [fev('pipelines/search.py', 18)] }],
    ],
  },
  [`${SYSTEM.money}@main`]: {
    description: 'Money and currency types shared by the payment systems.',
    aliases: ['@acme/money'],
    provides: [provide('package', 'npm:@acme/money', 'package.json', 2, { version: '2.4.1' })],
  },
  [`${SYSTEM.code}@simplify`]: {
    provides: [provide('http', 'GET /api/mesh', 'crates/graphit-app/src/source_server/local_ui.rs', 210, { origin: 'person', note: 'The mesh the local UI reads' })],
    consumes: [
      ['e17', { kind: 'http', identity: 'GET /v1/mesh', target: project(SYSTEM.broker, 'graphit-broker'), origin: 'agent', evidence: [fev('crates/graphit-app/src/broker_client/mesh.rs', 54)] }],
      ['e18', { kind: 'http', identity: 'PUT /v1/mesh/projects/{}', target: project(SYSTEM.broker, 'graphit-broker'), origin: 'agent', evidence: [fev('crates/graphit-app/src/broker_client/mesh.rs', 88)] }],
    ],
  },
  [`${SYSTEM.broker}@main`]: {
    provides: [provide('http', 'GET /v1/mesh', 'crates/broker-api/src/mesh.rs', 31), provide('http', 'PUT /v1/mesh/projects/{}', 'crates/broker-api/src/mesh.rs', 58)],
  },
  [`${SYSTEM.reports}@main`]: {},
}

export type MeshFiles = Record<string, MeshFile>

const toFile = (seed: Seed): MeshFile => ({
  ...(seed.description ? { description: seed.description } : {}),
  aliases: seed.aliases ?? [],
  provides: seed.provides ?? [],
  consumes: (seed.consumes ?? []).map(([, entry]) => entry),
  externals: seed.externals ?? [],
})

/** The mesh files the mock daemon starts with; save and delete change a copy. */
export function meshFilesSeed(): MeshFiles {
  return structuredClone(Object.fromEntries(Object.entries(SEEDS).map(([key, seed]) => [key, toFile(seed)])))
}

// ── Resolution ───────────────────────────────────────────────────────────────

const edgeKey = (from: string, version: string, kind: MeshKind, identity: string, to: string | undefined) => [from, version, kind, identity, to ?? ''].join('\u0000')

/** The seeds' edges keep readable ids (`e01`…); new ones get a hash, as the daemon's are. */
const NAMED = new Map<string, string>()
for (const [key, seed] of Object.entries(SEEDS)) {
  const [system, version] = splitKey(key)
  for (const [id, entry] of seed.consumes ?? []) {
    const identity = normaliseIdentity(entry.kind, entry.identity)
    const to = entry.kind === 'resource' ? resourceNode(system, identity) : targetNodeOf(entry.target)
    NAMED.set(edgeKey(system, version, entry.kind, identity, to), id)
  }
}

function splitKey(key: string): [string, string] {
  const at = key.indexOf('@')
  return [key.slice(0, at), key.slice(at + 1)]
}

function edgeId(from: string, version: string, kind: MeshKind, identity: string, to: string | undefined): string {
  const key = edgeKey(from, version, kind, identity, to)
  const named = NAMED.get(key)
  if (named) return named
  let hash = 0x811c9dc5
  for (let i = 0; i < key.length; i++) hash = Math.imul(hash ^ key.charCodeAt(i), 0x01000193) >>> 0
  return `m${hash.toString(16).padStart(8, '0')}`
}

const graphEvidence = (evidence: MeshFileEvidence[]): MeshEvidence[] =>
  evidence.slice(0, 8).map((e) => ({ path: e.path, start_line: e.line ?? 1, end_line: e.end_line ?? e.line ?? 1 }))

/** An entry of a mesh file as the document records it. */
export function itemOf(entry: MeshEntry, side: 'provides' | 'consumes'): MeshItem {
  const role = entry.role && isInterfaceRole(entry.role) === (side === 'provides') ? entry.role : defaultRole(side, entry.kind)
  return {
    kind: entry.kind,
    identity: normaliseIdentity(entry.kind, entry.identity),
    role,
    ...(entry.version ? { version: entry.version } : {}),
    ...(entry.target ? { target: entry.target } : {}),
    origin: entry.origin,
    evidence: graphEvidence(entry.evidence),
    ...(entry.note ? { note: entry.note } : {}),
  }
}

type Doc = { id: string; name: string; version: string; file: MeshFile }

/** Every project version with a mesh file, by project id, versions in the project's order. */
function corpus(files: MeshFiles): Map<string, Doc[]> {
  const docs = new Map<string, Doc[]>()
  for (const project of MESH_PROJECTS) {
    const versions = project.versions.filter((v) => files[`${project.id}@${v}`])
    if (versions.length) docs.set(project.id, versions.map((version) => ({ id: project.id, name: project.name, version, file: files[`${project.id}@${version}`]! })))
  }
  return docs
}

function defaultDoc(docs: Map<string, Doc[]>, id: string): Doc | undefined {
  const versions = docs.get(id)
  return versions?.find((d) => d.version === 'main') ?? versions?.find((d) => d.version === 'master') ?? versions?.[0]
}

const docAt = (docs: Map<string, Doc[]>, id: string, version: string | null | undefined) => (version ? docs.get(id)?.find((d) => d.version === version) : defaultDoc(docs, id))

/** Edges only the Broker would show: a system the caller may not read, in both directions. */
const RESTRICTED_EDGES: MeshEdge[] = [
  { id: 'e14', kind: 'graphql', identity: 'query.customer', from: { system: SYSTEM.analytics, version: 'main' }, to: { system: SYSTEM.anon, version: '' }, status: 'resolved', origins: ['agent'], evidence: [] },
  { id: 'e15', kind: 'http', identity: 'GET /orders/{}', from: { system: SYSTEM.anon, version: '' }, to: { system: SYSTEM.orders, version: 'main' }, status: 'resolved', origins: ['agent'], evidence: [] },
]

function edgesFrom(docs: Map<string, Doc[]>, from: Doc): MeshEdge[] {
  const edges: MeshEdge[] = []
  for (const entry of from.file.consumes) {
    const item = itemOf(entry, 'consumes')
    let to: MeshEdge['to']
    let status: EdgeStatus
    if (entry.kind === 'resource') {
      const node = resourceNode(from.id, item.identity)
      if (!node) continue
      to = { system: node, version: '' }
      status = 'resolved'
    } else {
      const target = targetNodeOf(entry.target)
      if (!target) {
        to = null
        status = 'unresolved'
      } else if (target === from.id) continue
      else if (target.startsWith('external:')) {
        to = { system: target, version: '' }
        status = 'external'
      } else {
        const provider = docAt(docs, target, entry.target?.version) ?? defaultDoc(docs, target)
        if (provider) {
          const satisfied = provider.file.provides.some((p) => {
            const offered = itemOf(p, 'provides')
            return isInterfaceRole(offered.role) && offered.kind === item.kind && matches(item.kind, item.identity, offered.identity)
          })
          to = { system: target, version: provider.version }
          status = satisfied ? 'resolved' : 'drift'
        } else {
          to = { system: target, version: entry.target?.version ?? '' }
          status = 'unresolved'
        }
      }
    }
    const id = edgeId(from.id, from.version, item.kind, item.identity, to?.system)
    if (edges.some((e) => e.id === id)) continue
    edges.push({
      id,
      kind: item.kind,
      identity: item.identity,
      from: { system: from.id, version: from.version },
      to,
      status,
      origins: [item.origin],
      ...(item.version ? { version: item.version } : {}),
      evidence: item.evidence,
      ...(item.note ? { note: item.note } : {}),
    })
  }
  return edges
}

const bySeedOrder = (a: MeshEdge, b: MeshEdge) => a.id.localeCompare(b.id)

function projectNode(docs: Map<string, Doc[]>, id: string, version?: string | null): MeshSystem | undefined {
  const versions = docs.get(id)
  const doc = docAt(docs, id, version) ?? defaultDoc(docs, id)
  if (!versions || !doc) return undefined
  const updated = new Date(at(30 + doc.name.length * 7)).toISOString()
  return {
    id,
    node: 'project',
    name: doc.name,
    ...(doc.file.description ? { description: doc.file.description } : {}),
    anonymous: false,
    version: doc.version,
    versions: versions.map((d) => d.version),
    aliases: [...new Set(doc.file.aliases.map((a) => a.toLowerCase()))].sort(),
    labels: {},
    interfaces: doc.file.provides.length,
    dependencies: doc.file.consumes.length,
    updated_at: updated,
    mapped: true,
  }
}

const ANON: MeshSystem = { id: SYSTEM.anon, node: 'project', name: null, anonymous: true, version: null, versions: [], aliases: [], labels: {}, interfaces: 0, dependencies: 0, mapped: true }

const synthetic = (id: string, node: MeshSystem['node'], name: string | null, extra: Partial<MeshSystem> = {}): MeshSystem => ({
  id,
  node,
  name,
  anonymous: false,
  version: null,
  versions: [],
  aliases: [],
  labels: {},
  interfaces: 0,
  dependencies: 0,
  mapped: true,
  ...extra,
})

/** Outside systems as every default file registers them, merged by id. */
export function registeredExternals(files: MeshFiles): Map<string, MeshExternal> {
  const docs = corpus(files)
  const externals = new Map<string, MeshExternal>()
  for (const id of docs.keys()) {
    for (const external of defaultDoc(docs, id)!.file.externals) {
      const merged = externals.get(external.id) ?? { ...external, aliases: [] }
      merged.aliases = [...new Set([...merged.aliases, ...external.aliases])].sort()
      externals.set(external.id, merged)
    }
  }
  return externals
}

/** Nodes the edges reach that have no mesh file here: resources, outside systems and projects whose mesh is not in this view. */
function syntheticNodes(files: MeshFiles, docs: Map<string, Doc[]>, edges: MeshEdge[], starts: Doc[]): MeshSystem[] {
  const externals = registeredExternals(files)
  const hints = new Map<string, string>()
  for (const doc of starts) for (const entry of doc.file.consumes) if (entry.target?.project && entry.target.name && !hints.has(entry.target.project)) hints.set(entry.target.project, entry.target.name)
  const nodes = new Map<string, MeshSystem>()
  for (const edge of edges) {
    const to = edge.to?.system
    if (!to || nodes.has(to) || docs.has(to) || to === SYSTEM.anon) continue
    if (to.startsWith('resource:')) {
      const rest = to.slice('resource:'.length)
      const at = rest.lastIndexOf('@')
      const identity = at >= 0 ? rest.slice(0, at) : rest
      const labels: Record<string, string[]> = { engine: [identity.split('://')[0]!] }
      if (at >= 0) labels.local_to = [rest.slice(at + 1)]
      const owners = [...docs.keys()].filter((id) =>
        defaultDoc(docs, id)!.file.provides.some((p) => p.kind === 'resource' && (matches('resource', identity, normaliseIdentity('resource', p.identity)) || matches('resource', normaliseIdentity('resource', p.identity), identity))),
      )
      if (owners.length) labels.owner = owners
      nodes.set(to, synthetic(to, 'resource', identity, { labels }))
    } else if (to.startsWith('external:')) {
      const external = externals.get(to.slice('external:'.length))
      nodes.set(to, synthetic(to, 'external', external?.name ?? to.slice('external:'.length), external ? { aliases: external.aliases, ...(external.note ? { description: external.note } : {}) } : {}))
    } else {
      nodes.set(to, synthetic(to, 'project', hints.get(to) ?? null, { mapped: false }))
    }
  }
  return [...nodes.values()]
}

export type MeshScopeName = 'local' | 'broker'

/** The graph of the files: one node per system in both modes; `all` adds the edges of non-default versions. */
export function resolveMeshGraph(files: MeshFiles, version: 'default' | 'all' = 'default', scope: MeshScopeName = 'local') {
  const docs = corpus(files)
  const starts = version === 'all' ? [...docs.values()].flat() : [...docs.keys()].map((id) => defaultDoc(docs, id)!)
  const edges = [...starts.flatMap((doc) => edgesFrom(docs, doc)), ...RESTRICTED_EDGES].sort(bySeedOrder)
  const systems = [...[...docs.keys()].map((id) => projectNode(docs, id)!), ANON, ...syntheticNodes(files, docs, edges, starts)]
  return { format: 'graphit.mesh.graph/v2' as const, scope, systems, edges }
}

/** The graph of the seed files. */
export function meshGraphFixture(version: 'default' | 'all' = 'default', kind?: string, scope: MeshScopeName = 'local') {
  const graph = resolveMeshGraph(meshFilesSeed(), version, scope)
  return kind ? { ...graph, edges: graph.edges.filter((e) => e.kind === kind) } : graph
}

/** A project id, name or alias, as `Corpus::find` reads it. */
export function findProject(files: MeshFiles, reference: string): string | undefined {
  const docs = corpus(files)
  const lower = reference.trim().toLowerCase()
  for (const [id, versions] of docs) if (id === reference || versions.some((d) => d.name.toLowerCase() === lower || d.file.aliases.map((a) => a.toLowerCase()).includes(lower))) return id
  return undefined
}

/** One system at a version (its default when omitted), or undefined. */
export function resolveMeshSystem(files: MeshFiles, reference: string, version?: string | null, scope: MeshScopeName = 'local') {
  const docs = corpus(files)
  const id = findProject(files, reference)
  if (!id) return undefined
  const doc = docAt(docs, id, version)
  if (!doc) return undefined
  const restricted = (edge: MeshEdge) => edge.from.system === id || edge.to?.system === id
  const outbound = [...edgesFrom(docs, doc), ...RESTRICTED_EDGES.filter((e) => e.from.system === id && e.from.version === doc.version)].sort(bySeedOrder)
  const inbound = [
    ...[...docs.keys()]
      .filter((other) => other !== id)
      .flatMap((other) => edgesFrom(docs, defaultDoc(docs, other)!))
      .filter((e) => e.to?.system === id && e.to.version === doc.version),
    ...RESTRICTED_EDGES.filter((e) => restricted(e) && e.to?.system === id && e.to.version === doc.version),
  ].sort(bySeedOrder)
  const items = (side: 'provides' | 'consumes') => doc.file[side].map((entry) => itemOf(entry, side))
  const all = [...items('provides'), ...items('consumes')]
  const project = MESH_PROJECTS.find((p) => p.id === id)!
  return {
    format: 'graphit.mesh.system/v2' as const,
    scope,
    system: projectNode(docs, id, doc.version)!,
    document: {
      format: 'graphit.mesh/v2' as const,
      project: { id, name: doc.name },
      version: doc.version,
      commit: project.commit,
      generated_at: new Date(at(12)).toISOString(),
      digest: `${project.commit}${'0'.repeat(56)}`,
      ...(doc.file.description ? { description: doc.file.description } : {}),
      aliases: doc.file.aliases,
      externals: doc.file.externals,
      interfaces: all.filter((item) => isInterfaceRole(item.role)),
      dependencies: all.filter((item) => !isInterfaceRole(item.role)),
    },
    inbound,
    outbound,
  }
}

/** One system of the seed files. */
export function meshSystemFixture(project: string, version?: string | null) {
  return resolveMeshSystem(meshFilesSeed(), project, version)
}

// ── Impact and outage ────────────────────────────────────────────────────────

type ImpactSource = { edges: MeshEdge[]; node: (system: string) => MeshSystem; has: (system: string) => boolean }

/** The default-version graph of some files as an impact and outage source. */
export function impactSource(files: MeshFiles): ImpactSource {
  const graph = resolveMeshGraph(files, 'default')
  const nodes = new Map(graph.systems.map((s) => [s.id, s]))
  return { edges: graph.edges, node: (system) => nodes.get(system) ?? ANON, has: (system) => nodes.has(system) }
}

/**
 * Systems reached from an interface through consumer edges, nearest first, one entry per system.
 * `path` lists the edge ids from the interface to the system.
 */
export function meshImpactFixture(project: string, version: string, kind: MeshKind, identity: string, depth: number, mesh: ImpactSource = impactSource(meshFilesSeed())) {
  const seen = new Set([project])
  const hits: Array<{ system: MeshSystem; depth: number; path: string[] }> = []
  let frontier: Array<{ system: string; version: string | null; path: string[] }> = [{ system: project, version, path: [] }]
  for (let d = 1; d <= depth && frontier.length; d++) {
    const next: typeof frontier = []
    for (const step of frontier) {
      // The first step follows the interface at its version; later steps any consumer edge.
      const consumers = mesh.edges.filter(
        (e) => e.to?.system === step.system && e.status !== 'drift' && e.status !== 'external' && (d > 1 || (e.to.version === step.version && e.kind === kind && (!identity || e.identity === identity))),
      )
      for (const e of consumers) {
        if (seen.has(e.from.system)) continue
        seen.add(e.from.system)
        const hit = { system: mesh.node(e.from.system), depth: d, path: [...step.path, e.id] }
        hits.push(hit)
        next.push({ system: e.from.system, version: null, path: hit.path })
      }
    }
    frontier = next
  }
  const onPath = new Set(hits.flatMap((hit) => hit.path))
  const edges = mesh.edges.filter((e) => onPath.has(e.id))
  return { format: 'graphit.mesh.impact/v2' as const, scope: 'local' as const, origin: { system: project, version }, kind, identity, systems: hits, edges }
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
export function meshOutageFixture(system: string, depth: number, mesh: ImpactSource = impactSource(meshFilesSeed())) {
  if (!mesh.has(system)) return undefined
  const live = mesh.edges.filter((e) => e.status !== 'unresolved')
  const walk = (follow: (e: MeshEdge) => boolean) => {
    const reached = new Map<string, { depth: number; path: string[] }>()
    let frontier: Array<{ id: string; path: string[] }> = [{ id: system, path: [] }]
    for (let d = 1; d <= depth && frontier.length; d++) {
      const next: typeof frontier = []
      for (const step of frontier) {
        for (const e of live) {
          if (e.to?.system !== step.id || !follow(e) || e.from.system === system || reached.has(e.from.system)) continue
          const path = [...step.path, e.id]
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
  return { format: 'graphit.mesh.outage/v2' as const, scope: 'local' as const, origin: mesh.node(system), systems, edges: mesh.edges.filter((e) => onPath.has(e.id)) }
}

// ── The "large" scenario ─────────────────────────────────────────────────────

/**
 * A synthetic mesh of `size` systems (the "large" mock scenario), to review layout and drawing
 * at scale. Deterministic: each system consumes one or two earlier ones.
 */
export function meshLargeGraphFixture(size = 2500) {
  let seed = 42
  const random = () => ((seed = (seed * 1664525 + 1013904223) % 2 ** 32) / 2 ** 32)
  const statuses = ['resolved', 'resolved', 'resolved', 'resolved', 'resolved', 'drift', 'external', 'unresolved'] as const
  const plain = (i: number) => `L${String(i).padStart(5, '0')}`
  const id = (i: number) => (i % 97 === 13 ? `anon:${i}` : plain(i))
  const systems: MeshSystem[] = Array.from({ length: size }, (_, i) => ({
    id: id(i),
    node: 'project' as const,
    name: i % 97 === 13 ? null : `svc-${i}`,
    anonymous: i % 97 === 13,
    version: i % 97 === 13 ? null : 'main',
    versions: i % 97 === 13 ? [] : ['main'],
    aliases: [],
    labels: {},
    interfaces: 0,
    dependencies: 0,
    mapped: true,
  }))
  const edges: MeshEdge[] = []
  for (let i = 1; i < size; i++) {
    for (let j = 0; j < 1 + (i % 2); j++) {
      const kind = MESH_KIND_ORDER[Math.floor(random() * MESH_KIND_ORDER.length)]!
      const status = statuses[Math.floor(random() * statuses.length)]!
      const provider = Math.floor(random() * i)
      edges.push({
        id: `l${i}-${j}`,
        kind,
        identity: `${kind === 'http' ? 'GET /' : `${kind}:`}${plain(provider).toLowerCase()}/${j}`,
        from: { system: id(i), version: systems[i]!.version ?? '' },
        to: status === 'unresolved' || status === 'external' ? null : { system: id(provider), version: systems[provider]!.version ?? '' },
        status: status === 'external' ? 'unresolved' : status,
        origins: ['agent'],
        evidence: systems[i]!.anonymous ? [] : [{ path: `src/clients/${kind}.ts`, start_line: 10 + j, end_line: 12 + j }],
      })
    }
  }
  return { format: 'graphit.mesh.graph/v2' as const, scope: 'broker' as const, systems, edges }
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
  const asItem = (e: MeshEdge, role: MeshItem['role']): MeshItem => ({ kind: e.kind, identity: e.identity, role, origin: 'agent', evidence: e.evidence })
  const interfaces = [...new Map(inbound.map((e) => [`${e.kind}:${e.identity}`, asItem(e, 'serves')])).values()]
  return {
    format: 'graphit.mesh.system/v2' as const,
    scope: 'broker' as const,
    system,
    document: {
      format: 'graphit.mesh/v2' as const,
      project: { id: system.id, name: system.name! },
      version: 'main',
      generated_at: new Date(at(5)).toISOString(),
      digest: '0'.repeat(64),
      aliases: [],
      externals: [],
      interfaces,
      dependencies: outbound.map((e) => asItem(e, 'calls')),
    },
    inbound,
    outbound,
  }
}
