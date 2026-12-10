import type { EdgeStatus, MeshEdge, MeshEndpoint, MeshEvidence, MeshGraph, MeshImpact, MeshKind, MeshNodeType, MeshOutage, OutageEffect, MeshSystem } from '@/api/mesh'

/*
 * Turns the mesh graph into graph elements. Every system is one node, keyed by its id, also when
 * every version is shown: edges carry the versions on both ends. Resources (databases, caches,
 * brokers…), systems outside Graphit and projects whose mesh is not in this view are nodes of
 * their own. An edge whose entry names no target points at a "ghost" node named after its
 * identity, one per kind and identity.
 */

export type MeshNode = {
  /** The system id, or `ghost:<kind>:<name>`. */
  key: string
  label: string
  /** The default version; null for anonymous systems, resources, outside systems, unmapped projects and ghosts. */
  version: string | null
  anonymous: boolean
  /** A project others point at whose mesh is not in this view. */
  unmapped: boolean
  /** A target without a node of its own, not a system. */
  ghost: boolean
  /** What the node stands for; ghosts are `ghost`. */
  type: MeshNodeType | 'ghost'
  /** A resource's engine (`postgres`, `redis`…), when known. */
  engine?: string
}

export type MeshLink = { id: string; source: string; target: string; kind: MeshKind; status: EdgeStatus; edge: MeshEdge }

export type MeshElements = {
  nodes: MeshNode[]
  links: MeshLink[]
  byKey: Map<string, MeshNode>
  linkById: Map<string, MeshLink>
  /** The node an endpoint lands on. */
  resolve: (endpoint: Pick<MeshEndpoint, 'system'> | null | undefined) => MeshNode | undefined
}

/** What an edge without a target is drawn as: its identity. */
export function targetText(edge: MeshEdge): string {
  return edge.identity
}

/**
 * A system's name: restricted when the caller may not see it; a project known only by id (one
 * others point at without naming it) is shown by its id.
 */
export function systemLabel(system: Pick<MeshSystem, 'id' | 'name' | 'anonymous'>, restricted: string): string {
  if (system.anonymous || system.id.startsWith('anon:')) return restricted
  return system.name ?? system.id
}

/** The label of an endpoint's system, with its version when asked (anonymous versions are ""). */
export function endpointLabel(elements: MeshElements, endpoint: MeshEndpoint, restricted: string, withVersion = false): string {
  const label = elements.resolve(endpoint)?.label ?? (endpoint.system.startsWith('anon:') ? restricted : endpoint.system)
  return withVersion && endpoint.version ? `${label}@${endpoint.version}` : label
}

export function buildElements(graph: MeshGraph, restricted: string): MeshElements {
  const nodes: MeshNode[] = []
  const byKey = new Map<string, MeshNode>()
  for (const system of graph.systems) {
    if (byKey.has(system.id)) continue
    const engine = system.labels.engine?.[0]
    const node: MeshNode = {
      key: system.id,
      label: systemLabel(system, restricted),
      version: system.version,
      anonymous: system.anonymous,
      unmapped: system.node === 'project' && !system.anonymous && !system.mapped,
      ghost: false,
      type: system.node,
      ...(engine ? { engine } : {}),
    }
    nodes.push(node)
    byKey.set(node.key, node)
  }
  const resolve = (endpoint: Pick<MeshEndpoint, 'system'> | null | undefined) => (endpoint ? byKey.get(endpoint.system) : undefined)

  const links: MeshLink[] = []
  const linkById = new Map<string, MeshLink>()
  for (const edge of graph.edges) {
    const source = resolve(edge.from)
    if (!source) continue
    let target = resolve(edge.to)
    if (!target) {
      const text = targetText(edge)
      const key = `ghost:${edge.kind}:${text}`
      target = byKey.get(key)
      if (!target) {
        target = { key, label: text, version: null, anonymous: false, unmapped: false, ghost: true, type: 'ghost' }
        nodes.push(target)
        byKey.set(key, target)
      }
    }
    const link = { id: edge.id, source: source.key, target: target.key, kind: edge.kind, status: edge.status, edge }
    links.push(link)
    linkById.set(link.id, link)
  }
  return { nodes, links, byKey, linkById, resolve }
}

export type MeshFilters = { kinds: MeshKind[]; statuses: EdgeStatus[] }

/** Whether an edge passes the toolbar filters; an empty list lets everything through. */
export function passes(link: Pick<MeshLink, 'kind' | 'status'>, filters: MeshFilters): boolean {
  return (filters.kinds.length === 0 || filters.kinds.includes(link.kind)) && (filters.statuses.length === 0 || filters.statuses.includes(link.status))
}

/** Nodes that exist only because an edge reaches them: ghosts, resources, outside systems and unmapped projects. */
export const isProvided = (node: MeshNode) => node.type !== 'project' || node.unmapped

/**
 * Ids of the elements the filters hide: edges that fail them, and ghosts, resources, outside
 * systems and unmapped projects left without a visible edge.
 */
export function hiddenIds(elements: MeshElements, filters: MeshFilters): Set<string> {
  const hidden = new Set<string>()
  const used = new Set<string>()
  for (const link of elements.links) {
    if (passes(link, filters)) used.add(link.target)
    else hidden.add(link.id)
  }
  for (const node of elements.nodes) if (isProvided(node) && !used.has(node.key)) hidden.add(node.key)
  return hidden
}

export const ISSUE_STATUSES = ['drift', 'unresolved'] as const satisfies readonly EdgeStatus[]
export type IssueStatus = (typeof ISSUE_STATUSES)[number]

export function isIssue(edge: Pick<MeshEdge, 'status'>): edge is MeshEdge & { status: IssueStatus } {
  return (ISSUE_STATUSES as readonly string[]).includes(edge.status)
}

/** Searchable nodes: name, aliases, id and a resource's engine. Ghosts are not systems. */
export function matchSystems(graph: MeshGraph, elements: MeshElements, text: string, limit = 8): MeshNode[] {
  const term = text.trim().toLowerCase()
  if (!term) return []
  const scored: Array<[number, MeshNode]> = []
  for (const system of graph.systems) {
    const node = elements.byKey.get(system.id)
    if (!node) continue
    const names = [node.label, ...system.aliases, system.id, ...(system.labels.engine ?? [])].map((s) => s.toLowerCase())
    const score = names.reduce((best, name) => Math.max(best, name === term ? 3 : name.startsWith(term) ? 2 : name.includes(term) ? 1 : 0), 0)
    if (score) scored.push([score, node])
  }
  return scored
    .sort((a, b) => b[0] - a[0] || a[1].label.localeCompare(b[1].label))
    .slice(0, limit)
    .map(([, node]) => node)
}

export type ImpactHighlight = {
  origin: string
  /** Node key → depth (1 = direct consumers). */
  reached: Map<string, number>
  links: Set<string>
}

/** Graph nodes and edges an impact answer reaches, for highlighting. */
export function impactHighlight(impact: MeshImpact): ImpactHighlight {
  const reached = new Map<string, number>()
  const links = new Set<string>()
  for (const hit of impact.systems) {
    if (!reached.has(hit.system.id)) reached.set(hit.system.id, hit.depth)
    for (const id of hit.path) links.add(id)
  }
  return { origin: impact.origin.system, reached, links }
}

/** Impact hits grouped by depth, nearest first. */
export function byDepth<T extends { depth: number }>(hits: T[]): Array<[number, T[]]> {
  const groups = new Map<number, T[]>()
  for (const hit of hits) groups.set(hit.depth, [...(groups.get(hit.depth) ?? []), hit])
  return [...groups.entries()].sort((a, b) => a[0] - b[0])
}

/** Items grouped by kind in the contract's kind order. */
export function groupByKind<T extends { kind: MeshKind }>(items: T[], order: readonly MeshKind[]): Array<[MeshKind, T[]]> {
  return order.map((kind) => [kind, items.filter((item) => item.kind === kind)] as [MeshKind, T[]]).filter(([, group]) => group.length > 0)
}

/** Evidence an impact answer gives for a directly affected consumer: where it uses the contract. */
export function consumerEvidence(impact: MeshImpact, consumer: string): MeshEvidence[] {
  const seen = new Set<string>()
  const found: MeshEvidence[] = []
  for (const edge of impact.edges) {
    if (edge.from.system !== consumer || edge.to?.system !== impact.origin.system) continue
    for (const ev of edge.evidence) {
      const key = `${ev.path}:${ev.start_line}`
      if (!seen.has(key)) {
        seen.add(key)
        found.push(ev)
      }
    }
  }
  return found
}

export type OutageHighlight = {
  origin: string
  /** Node key → how the outage reaches it. */
  effects: Map<string, OutageEffect>
  /** Edge id → the worst effect it carries on a path. */
  links: Map<string, OutageEffect>
}

/** Graph nodes and edges an outage reaches, for highlighting. */
export function outageHighlight(outage: MeshOutage): OutageHighlight {
  const effects = new Map<string, OutageEffect>()
  const links = new Map<string, OutageEffect>()
  // `down` first, so an edge both kinds of path share is drawn as `down`.
  const hits = [...outage.systems].sort((a, b) => (a.effect === b.effect ? 0 : a.effect === 'down' ? -1 : 1))
  for (const hit of hits) {
    if (!effects.has(hit.system.id)) effects.set(hit.system.id, hit.effect)
    for (const id of hit.path) if (!links.has(id)) links.set(id, hit.effect)
  }
  return { origin: outage.origin.id, effects, links }
}

/** Outage hits grouped by effect (`down` first), then by depth. */
export function byEffect<T extends { effect: OutageEffect; depth: number }>(hits: T[]): Array<[OutageEffect, Array<[number, T[]]>]> {
  return (['down', 'degraded'] as const).map((effect) => [effect, byDepth(hits.filter((hit) => hit.effect === effect))] as [OutageEffect, Array<[number, T[]]>]).filter(([, groups]) => groups.length > 0)
}

/** The systems a path passes through before its last one: "via A → B". */
export function viaPath(elements: MeshElements, path: string[], restricted: string): string {
  // Each path edge is a consumer reading from the step before; the last one's consumer is the hit itself.
  return path
    .slice(0, -1)
    .map((id) => elements.linkById.get(id)?.edge.from)
    .filter((from) => from !== undefined)
    .map((from) => endpointLabel(elements, from, restricted))
    .join(' → ')
}

export type Contract = { kind: MeshKind; identity: string; consumers: string[]; edges: MeshEdge[] }

/** A provider's interfaces that others use: its inbound edges grouped by kind and identity, most used first. */
export function contractsInUse(inbound: MeshEdge[]): Contract[] {
  const groups = new Map<string, Contract>()
  for (const edge of inbound) {
    const key = `${edge.kind}\u0000${edge.identity}`
    const group = groups.get(key) ?? { kind: edge.kind, identity: edge.identity, consumers: [], edges: [] }
    if (!group.consumers.includes(edge.from.system)) group.consumers.push(edge.from.system)
    group.edges.push(edge)
    groups.set(key, group)
  }
  return [...groups.values()].sort((a, b) => b.consumers.length - a.consumers.length || a.kind.localeCompare(b.kind) || a.identity.localeCompare(b.identity))
}
