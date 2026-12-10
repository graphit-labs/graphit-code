import type { EdgeStatus, MeshEdge, MeshEndpoint, MeshGraph, MeshImpact, MeshKind, MeshSystem } from '@/api/mesh'

/*
 * Turns the mesh graph into graph elements. Every system is one node, keyed by its id, also when
 * every version is shown: edges carry the versions on both ends. An edge whose provider is
 * outside the mesh (`external`, `unresolved`) points at a "ghost" node named after its target
 * (or, without one, its identity), one per kind and name.
 */

export type MeshNode = {
  /** The system id, or `ghost:<kind>:<name>`. */
  key: string
  label: string
  /** The default version; null for anonymous systems and ghosts. */
  version: string | null
  anonymous: boolean
  /** A target outside the mesh, not a system. */
  ghost: boolean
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

/** What an external or unresolved edge points at: its target, else its identity. */
export function targetText(edge: MeshEdge): string {
  return edge.target || edge.identity
}

export function systemLabel(system: Pick<MeshSystem, 'name' | 'anonymous'>, restricted: string): string {
  return system.anonymous || !system.name ? restricted : system.name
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
    const node: MeshNode = { key: system.id, label: systemLabel(system, restricted), version: system.version, anonymous: system.anonymous || !system.name, ghost: false }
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
        target = { key, label: text, version: null, anonymous: false, ghost: true }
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

/** Ids of the elements the filters hide: edges that fail them and ghosts left without edges. */
export function hiddenIds(elements: MeshElements, filters: MeshFilters): Set<string> {
  const hidden = new Set<string>()
  const used = new Set<string>()
  for (const link of elements.links) {
    if (passes(link, filters)) used.add(link.target)
    else hidden.add(link.id)
  }
  for (const node of elements.nodes) if (node.ghost && !used.has(node.key)) hidden.add(node.key)
  return hidden
}

export const ISSUE_STATUSES = ['drift', 'unresolved', 'ambiguous'] as const satisfies readonly EdgeStatus[]
export type IssueStatus = (typeof ISSUE_STATUSES)[number]

export function isIssue(edge: Pick<MeshEdge, 'status'>): edge is MeshEdge & { status: IssueStatus } {
  return (ISSUE_STATUSES as readonly string[]).includes(edge.status)
}

/** Searchable systems: name, aliases and id. Ghosts are not systems. */
export function matchSystems(graph: MeshGraph, elements: MeshElements, text: string, limit = 8): MeshNode[] {
  const term = text.trim().toLowerCase()
  if (!term) return []
  const scored: Array<[number, MeshNode]> = []
  for (const system of graph.systems) {
    const node = elements.byKey.get(system.id)
    if (!node) continue
    const names = [node.label, ...system.aliases, system.id].map((s) => s.toLowerCase())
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
