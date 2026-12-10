import ELK from 'elkjs/lib/elk-api'
import type { ELK as ElkInstance, ElkNode, LayoutOptions } from 'elkjs/lib/elk-api'

/*
 * ELK layered layout, computed in a Web Worker so a mesh of a few thousand systems never freezes
 * the page. The worker script is ELK's own (elk-worker.min.js), inlined as text and started from
 * a Blob, because the app ships as one HTML file. Without Worker support (tests) there is no
 * ELK layout and the caller falls back to Cytoscape's built-in one.
 */

export type Size = { width: number; height: number }
export type Positions = Record<string, { x: number; y: number }>

/** Above this many nodes, the cheaper layered options keep the layout around a second or two. */
const LARGE = 400

function options(nodes: number): LayoutOptions {
  const common: LayoutOptions = {
    'elk.algorithm': 'layered',
    'elk.direction': 'RIGHT',
    // Cytoscape draws the edges itself, so ELK's orthogonal routing would be wasted work.
    'elk.edgeRouting': 'POLYLINE',
    'elk.spacing.nodeNode': '28',
    'elk.layered.spacing.nodeNodeBetweenLayers': '72',
    'elk.spacing.componentComponent': '48',
    'elk.separateConnectedComponents': 'true',
  }
  if (nodes <= LARGE) return { ...common, 'elk.layered.nodePlacement.strategy': 'BRANDES_KOEPF' }
  return {
    ...common,
    'elk.layered.thoroughness': '1',
    'elk.layered.crossingMinimization.strategy': 'NONE',
    'elk.layered.nodePlacement.strategy': 'SIMPLE',
    'elk.spacing.nodeNode': '16',
    'elk.layered.spacing.nodeNodeBetweenLayers': '48',
  }
}

let elk: ElkInstance | null = null
let workerUrl: string | null = null

export const canUseWorker = () => typeof Worker !== 'undefined' && typeof URL.createObjectURL === 'function'

async function instance(): Promise<ElkInstance> {
  if (elk) return elk
  if (!workerUrl) {
    const { default: source } = await import('elkjs/lib/elk-worker.min.js?raw')
    workerUrl = URL.createObjectURL(new Blob([source], { type: 'text/javascript' }))
  }
  const url = workerUrl
  elk = new ELK({ workerFactory: () => new Worker(url) })
  return elk
}

/** Stops a layout still running (a newer graph replaced it). */
export function cancelLayout() {
  elk?.terminateWorker()
  elk = null
}

/**
 * Top-left positions are converted to centres, which is what Cytoscape's preset layout wants.
 * Returns null when no worker can run here.
 */
export async function elkLayout(nodes: Array<{ id: string } & Size>, edges: Array<{ id: string; source: string; target: string }>): Promise<Positions | null> {
  if (!canUseWorker() || nodes.length === 0) return null
  const ids = new Set(nodes.map((n) => n.id))
  const graph: ElkNode = {
    id: 'root',
    layoutOptions: options(nodes.length),
    children: nodes.map((n) => ({ id: n.id, width: n.width, height: n.height })),
    // Self loops and edges to missing nodes add nothing to the layout.
    edges: edges.filter((e) => e.source !== e.target && ids.has(e.source) && ids.has(e.target)).map((e) => ({ id: e.id, sources: [e.source], targets: [e.target] })),
  }
  const result = await (await instance()).layout(graph)
  const positions: Positions = {}
  for (const child of result.children ?? []) positions[child.id] = { x: (child.x ?? 0) + (child.width ?? 0) / 2, y: (child.y ?? 0) + (child.height ?? 0) / 2 }
  return positions
}
