import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import cytoscape, { type Core, type ElementDefinition } from 'cytoscape'
import { LoaderCircle, Maximize, Minus, Plus } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'
import type { ImpactHighlight, MeshElements, OutageHighlight } from './elements'
import { graphStyle, nodeHeight, nodeWidth, readPalette } from './graphStyle'
import { cancelLayout, elkLayout } from './layout'

export type MeshSelection = { type: 'system'; key: string } | { type: 'edge'; id: string } | null

/** Beyond this many elements, Cytoscape draws cheaper edges and skips them while panning. */
const LARGE = 1500
const MAX_ZOOM = 3
const FOCUS_ZOOM = 1.4

/** Canvas 2D is missing in test DOMs; Cytoscape then runs headless (state without drawing). */
function canDraw(): boolean {
  try {
    return !!document.createElement('canvas').getContext('2d')
  } catch {
    return false
  }
}

function definitions(elements: MeshElements): ElementDefinition[] {
  return [
    ...elements.nodes.map((node) => ({
      group: 'nodes' as const,
      data: { id: node.key, label: node.label, anonymous: node.anonymous, unmapped: node.unmapped, ghost: node.ghost, type: node.type, width: nodeWidth(node.label) },
    })),
    ...elements.links.map((link) => ({
      group: 'edges' as const,
      data: { id: link.id, source: link.source, target: link.target, kind: link.kind, status: link.status, identity: link.edge.identity },
    })),
  ]
}

/**
 * The mesh as a graph: systems, resources and outside systems are nodes, relations are edges
 * coloured by kind and styled by status. Layout is ELK's layered algorithm (in a worker); zoom,
 * pan, fit and selection are Cytoscape's. Filters hide elements without moving the others. An
 * impact or an outage fades everything it does not reach.
 */
export function MeshGraph({
  elements,
  hidden,
  selection,
  impact,
  outage = null,
  onSelect,
  className,
}: {
  elements: MeshElements
  hidden: Set<string>
  selection: MeshSelection
  impact: ImpactHighlight | null
  outage?: OutageHighlight | null
  onSelect: (selection: MeshSelection) => void
  className?: string
}) {
  const { t } = useTranslation()
  const container = useRef<HTMLDivElement>(null)
  const cyRef = useRef<Core | null>(null)
  const tapped = useRef(false)
  const drawn = useRef(false)
  const onSelectRef = useRef(onSelect)
  const [laying, setLaying] = useState(false)
  const [ready, setReady] = useState(0)
  const large = elements.nodes.length + elements.links.length > LARGE

  useEffect(() => {
    onSelectRef.current = onSelect
  }, [onSelect])

  // One Cytoscape instance, recreated only when the graph crosses the size where cheaper drawing pays.
  useEffect(() => {
    const draw = canDraw()
    drawn.current = draw
    const cy = cytoscape({
      container: draw ? container.current : undefined,
      headless: !draw,
      styleEnabled: true,
      minZoom: 0.05,
      maxZoom: MAX_ZOOM,
      boxSelectionEnabled: false,
      selectionType: 'single',
      hideEdgesOnViewport: large,
      textureOnViewport: large,
    })
    cy.on('tap', 'node', (event) => {
      tapped.current = true
      const node = event.target
      if (node.data('ghost')) {
        // A ghost stands for what an edge names: selecting it shows that edge.
        const edge = node.connectedEdges(':visible').first()
        onSelectRef.current(edge.nonempty() ? { type: 'edge', id: edge.id() } : null)
      } else onSelectRef.current({ type: 'system', key: node.id() })
    })
    cy.on('tap', 'edge', (event) => {
      tapped.current = true
      onSelectRef.current({ type: 'edge', id: event.target.id() })
    })
    cy.on('tap', (event) => {
      if (event.target === cy) onSelectRef.current(null)
    })
    // The panel beside the graph and the sidebar change its size without a window resize.
    const resize = new ResizeObserver(() => cy.resize())
    if (container.current) resize.observe(container.current)
    cyRef.current = cy
    return () => {
      resize.disconnect()
      cy.destroy()
      cyRef.current = null
    }
  }, [large])

  // Theme: restyle whenever the root's class (light/dark) changes.
  useEffect(() => {
    const cy = cyRef.current
    if (!cy) return
    const apply = () => cy.style(graphStyle(readPalette(), large))
    apply()
    const observer = new MutationObserver(apply)
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] })
    return () => observer.disconnect()
  }, [large])

  // Elements and layout.
  useEffect(() => {
    const cy = cyRef.current
    if (!cy) return
    let stale = false
    cy.batch(() => {
      cy.elements().remove()
      cy.add(definitions(elements))
    })
    setLaying(true)
    const nodes = elements.nodes.map((node) => ({ id: node.key, width: nodeWidth(node.label), height: nodeHeight(node.type) }))
    const edges = elements.links.map((link) => ({ id: link.id, source: link.source, target: link.target }))
    elkLayout(nodes, edges)
      .catch((error: unknown) => {
        console.error('Mesh layout failed', error)
        return null
      })
      .then((positions) => {
        if (stale) return
        const layout = positions
          ? cy.layout({ name: 'preset', positions, fit: true, padding: 32, animate: false })
          : cy.layout({ name: 'breadthfirst', directed: true, fit: true, padding: 32, animate: false, spacingFactor: 1.1 })
        layout.run()
        setLaying(false)
        setReady((n) => n + 1)
      })
    return () => {
      stale = true
      cancelLayout()
    }
  }, [elements, large])

  // Filters, selection, impact and outage as classes.
  useEffect(() => {
    const cy = cyRef.current
    if (!cy) return
    const overlay = !!impact || !!outage
    cy.batch(() => {
      cy.elements().removeClass('hidden faded selected impact impact-origin outage-origin outage-down outage-degraded')
      cy.elements().forEach((element) => {
        if (hidden.has(element.id())) element.addClass('hidden')
      })
      if (outage) {
        cy.elements().addClass('faded')
        cy.getElementById(outage.origin).removeClass('faded hidden').addClass('outage-origin')
        for (const [key, effect] of outage.effects) cy.getElementById(key).removeClass('faded hidden').addClass(`outage-${effect}`)
        for (const [id, effect] of outage.links) cy.getElementById(id).removeClass('faded hidden').addClass(`outage-${effect}`)
      } else if (impact) {
        cy.elements().addClass('faded')
        cy.getElementById(impact.origin).removeClass('faded').addClass('impact-origin')
        for (const key of impact.reached.keys()) cy.getElementById(key).removeClass('faded').addClass('impact')
        for (const id of impact.links) cy.getElementById(id).removeClass('faded').addClass('impact')
      }
      if (selection?.type === 'system') {
        const node = cy.getElementById(selection.key)
        node.addClass('selected')
        if (!overlay) {
          cy.elements().addClass('faded')
          node.closedNeighborhood().removeClass('faded')
        }
      } else if (selection?.type === 'edge') {
        const edge = cy.getElementById(selection.id)
        edge.addClass('selected').removeClass('faded hidden')
        edge.connectedNodes().removeClass('faded hidden')
      }
    })
  }, [hidden, selection, impact, outage, ready])

  // Bring an element chosen outside the graph (search, issues, impact, outage) into view.
  useEffect(() => {
    const cy = cyRef.current
    if (!cy || !drawn.current) return
    if (tapped.current) {
      tapped.current = false
      return
    }
    let target
    if (outage) target = cy.$('.outage-origin, .outage-down, .outage-degraded')
    else if (impact) target = cy.$('.impact, .impact-origin')
    else if (selection?.type === 'system') target = cy.getElementById(selection.key)
    else if (selection?.type === 'edge') target = cy.getElementById(selection.id).union(cy.getElementById(selection.id).connectedNodes())
    if (!target || target.empty()) return
    // Fitting one node or edge would zoom far in; keep it at a readable size.
    cy.maxZoom(FOCUS_ZOOM)
    cy.animate({ fit: { eles: target, padding: 72 } }, { duration: 260, complete: () => cy.maxZoom(MAX_ZOOM) })
  }, [selection, impact, outage, ready])

  const zoom = (factor: number) => {
    const cy = cyRef.current
    if (!cy) return
    cy.zoom({ level: cy.zoom() * factor, renderedPosition: { x: cy.width() / 2, y: cy.height() / 2 } })
  }
  const fit = () => cyRef.current?.animate({ fit: { eles: cyRef.current.elements(':visible'), padding: 32 } }, { duration: 200 })

  const visibleSystems = elements.nodes.filter((node) => !node.ghost && !hidden.has(node.key)).length
  const visibleLinks = elements.links.filter((link) => !hidden.has(link.id)).length

  return (
    <div className={cn('relative overflow-hidden rounded-lg border bg-surface', className)}>
      <div
        ref={container}
        role="img"
        aria-label={t('mesh.graph.label', { systems: visibleSystems, edges: visibleLinks })}
        className="size-full [background-image:radial-gradient(var(--border)_1px,transparent_1px)] [background-size:20px_20px]"
      />
      {laying && (
        <div role="status" className="absolute left-3 top-3 inline-flex items-center gap-2 rounded-md border bg-surface px-2.5 py-1 text-sm text-fg-muted shadow-sm">
          <LoaderCircle aria-hidden className="size-3.5 motion-safe:animate-spin" />
          {t('mesh.graph.laying')}
        </div>
      )}
      <div role="toolbar" aria-label={t('mesh.graph.controls')} className="absolute bottom-3 right-3 flex flex-col gap-1 rounded-md border bg-surface p-1 shadow-sm">
        <Tooltip content={t('mesh.graph.zoomIn')} side="left">
          <Button variant="ghost" size="icon-sm" aria-label={t('mesh.graph.zoomIn')} onClick={() => zoom(1.25)}>
            <Plus />
          </Button>
        </Tooltip>
        <Tooltip content={t('mesh.graph.zoomOut')} side="left">
          <Button variant="ghost" size="icon-sm" aria-label={t('mesh.graph.zoomOut')} onClick={() => zoom(0.8)}>
            <Minus />
          </Button>
        </Tooltip>
        <Tooltip content={t('mesh.graph.fit')} side="left">
          <Button variant="ghost" size="icon-sm" aria-label={t('mesh.graph.fit')} onClick={fit}>
            <Maximize />
          </Button>
        </Tooltip>
      </div>
    </div>
  )
}
