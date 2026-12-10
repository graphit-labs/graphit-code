import type { StylesheetJson } from 'cytoscape'
import { MESH_KINDS } from '@/api/mesh'

/*
 * Cytoscape draws on a canvas, so it needs real colours: they are read from the design tokens
 * (src/styles/index.css) whenever the light or dark theme is applied.
 */

const TOKENS = ['surface', 'surface-2', 'bg', 'border-strong', 'fg', 'fg-muted', 'fg-subtle', 'accent', 'warning', 'warning-soft', 'danger', 'danger-soft', 'accent-soft', 'font-sans'] as const
type Token = (typeof TOKENS)[number] | `mesh-${(typeof MESH_KINDS)[number]}`
export type Palette = Record<Token, string>

export function readPalette(root: Element = document.documentElement): Palette {
  const css = getComputedStyle(root)
  const read = (name: string, fallback: string) => css.getPropertyValue(`--${name}`).trim() || fallback
  const palette = {} as Palette
  for (const token of TOKENS) palette[token] = read(token, token === 'font-sans' ? 'sans-serif' : '#888888')
  // Cytoscape accepts only double-quoted family names.
  palette['font-sans'] = palette['font-sans'].replaceAll("'", '"')
  for (const kind of MESH_KINDS) palette[`mesh-${kind}`] = read(`mesh-${kind}`, '#888888')
  return palette
}

export const NODE_HEIGHT = 34
/** Resources are drawn as a drum, a little taller than a system. */
export const nodeHeight = (type: string) => (type === 'resource' ? NODE_HEIGHT + 6 : NODE_HEIGHT)
/** A node's width follows its label (Cytoscape cannot size a node to text by itself). */
export const nodeWidth = (label: string) => Math.min(240, Math.max(72, 20 + label.length * 7.2))

export function graphStyle(p: Palette, large: boolean): StylesheetJson {
  return [
    {
      selector: 'node',
      style: {
        shape: 'round-rectangle',
        width: 'data(width)',
        height: NODE_HEIGHT,
        'background-color': p.surface,
        'border-width': 1.5,
        'border-color': p['border-strong'],
        label: 'data(label)',
        color: p.fg,
        'font-family': p['font-sans'],
        'font-size': 12,
        'font-weight': 500,
        'text-valign': 'center',
        'text-halign': 'center',
        'text-max-width': '220px',
        'text-wrap': 'ellipsis',
        'min-zoomed-font-size': large ? 8 : 0,
        'transition-property': 'opacity',
        'transition-duration': 120,
      },
    },
    {
      selector: 'node[?anonymous]',
      style: { 'background-color': p['surface-2'], color: p['fg-subtle'], 'font-style': 'italic', 'border-style': 'dashed', 'border-color': p['fg-subtle'] },
    },
    {
      selector: 'node[?ghost]',
      style: {
        shape: 'round-rectangle',
        'background-opacity': 0,
        'border-style': 'dashed',
        'border-color': p['fg-subtle'],
        color: p['fg-muted'],
        'font-family': 'monospace',
        'font-size': 11,
      },
    },
    {
      // A resource (database server, cache, broker…): a drum, outlined in the resource colour.
      selector: 'node[type = "resource"]',
      style: {
        shape: 'barrel',
        height: nodeHeight('resource'),
        'border-width': 2,
        'border-color': p['mesh-resource'],
        'font-family': 'monospace',
        'font-size': 11,
      },
    },
    {
      // A project others point at whose mesh is not here: muted, with a dashed outline.
      selector: 'node[?unmapped]',
      style: { 'background-color': p['surface-2'], color: p['fg-muted'], 'border-style': 'dashed', 'border-color': p['fg-subtle'], 'border-width': 1.5 },
    },
    {
      // A system outside Graphit: muted, with a dotted outline.
      selector: 'node[type = "external"]',
      style: {
        'background-color': p['surface-2'],
        'border-style': 'dotted',
        'border-width': 2,
        'border-color': p['fg-subtle'],
        color: p['fg-muted'],
      },
    },
    {
      selector: 'edge',
      style: {
        width: 1.6,
        'curve-style': large ? 'haystack' : 'bezier',
        'target-arrow-shape': large ? 'none' : 'triangle',
        'arrow-scale': 0.9,
        'line-color': p['fg-subtle'],
        'target-arrow-color': p['fg-subtle'],
        opacity: 0.9,
        'transition-property': 'opacity',
        'transition-duration': 120,
      },
    },
    ...MESH_KINDS.map((kind) => ({
      selector: `edge[kind = "${kind}"]`,
      style: { 'line-color': p[`mesh-${kind}`], 'target-arrow-color': p[`mesh-${kind}`] },
    })),
    { selector: 'edge[status = "external"], edge[status = "unresolved"]', style: { 'line-style': 'dashed', 'line-dash-pattern': [6, 4] } },
    { selector: 'edge[status = "unresolved"]', style: { opacity: 0.75 } },
    { selector: 'edge[status = "drift"]', style: { 'line-color': p.warning, 'target-arrow-color': p.warning, width: 2.6 } },
    { selector: '.hidden', style: { display: 'none' } },
    { selector: '.faded', style: { opacity: 0.18 } },
    { selector: 'node.outage-origin', style: { 'border-color': p.danger, 'border-width': 4, 'background-color': p['danger-soft'], 'font-weight': 700 } },
    { selector: 'node.outage-down', style: { 'border-color': p.danger, 'border-width': 3, 'background-color': p['danger-soft'] } },
    { selector: 'node.outage-degraded', style: { 'border-color': p.warning, 'border-width': 3, 'border-style': 'dashed', 'background-color': p['warning-soft'] } },
    { selector: 'edge.outage-down', style: { 'line-color': p.danger, 'target-arrow-color': p.danger, width: 3.2, opacity: 1, 'z-index': 9 } },
    { selector: 'edge.outage-degraded', style: { 'line-color': p.warning, 'target-arrow-color': p.warning, width: 3, opacity: 1, 'line-style': 'dashed', 'z-index': 8 } },
    { selector: 'node.selected', style: { 'border-color': p.accent, 'border-width': 3, 'background-color': p['accent-soft'] } },
    {
      selector: 'edge.selected',
      style: {
        width: 3.5,
        opacity: 1,
        label: 'data(identity)',
        'font-family': 'monospace',
        'font-size': 10,
        color: p.fg,
        // Above the line, outlined against the canvas, so the label never covers the edge.
        'text-outline-color': p.surface,
        'text-outline-width': 2,
        'text-margin-y': -9,
        'text-rotation': 'autorotate',
        'z-index': 10,
      },
    },
    { selector: 'node.impact-origin', style: { 'border-color': p.accent, 'border-width': 3 } },
    { selector: 'node.impact', style: { 'border-color': p.warning, 'border-width': 3, 'background-color': p['warning-soft'] } },
    { selector: 'edge.impact', style: { width: 3, opacity: 1, 'z-index': 9 } },
    { selector: 'core', style: { 'active-bg-color': p.accent, 'selection-box-color': p['accent-soft'] } },
  ] as StylesheetJson
}
