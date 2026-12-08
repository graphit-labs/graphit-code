/*
 * Selections in rendered markdown mapped back to the markdown source.
 *
 * `rehypeSourceOffsets` marks every rendered element with the source range of the markdown node
 * it came from (`data-src-start` / `data-src-end`, from the mdast positions remark-rehype keeps).
 * `sourceRange` then turns a DOM selection inside the rendered document into source offsets: the
 * rendered text of each marked element is aligned with its source (markdown syntax such as `**`,
 * link targets or list markers only adds characters around the text), so a selection maps to the
 * exact passage of the source it shows.
 */

type HastNode = {
  type: string
  properties?: Record<string, unknown>
  children?: HastNode[]
  position?: { start?: { offset?: number }; end?: { offset?: number } }
}

/** Rehype plugin: `data-src-start` / `data-src-end` (UTF-16 offsets into the source) on every element. */
export function rehypeSourceOffsets() {
  return (tree: HastNode) => {
    const visit = (node: HastNode) => {
      const start = node.position?.start?.offset
      const end = node.position?.end?.offset
      if (node.type === 'element' && start !== undefined && end !== undefined) {
        node.properties = { ...node.properties, dataSrcStart: String(start), dataSrcEnd: String(end) }
      }
      node.children?.forEach(visit)
    }
    visit(tree)
  }
}

function range(element: Element): [number, number] | null {
  const start = Number(element.getAttribute('data-src-start'))
  const end = Number(element.getAttribute('data-src-end'))
  return element.hasAttribute('data-src-start') && Number.isFinite(start) && Number.isFinite(end) && start <= end ? [start, end] : null
}

/**
 * For every character of `root.textContent`, the source offset it was rendered from. Text of a
 * marked element is matched inside that element's source range; text between marked children is
 * matched in the gap between them. A character the source does not contain (an entity, a copy
 * button's label) maps to the position reached so far.
 */
export function alignText(root: Element, source: string): number[] {
  const out: number[] = []
  const walk = (element: Element, from: number, to: number) => {
    let cursor = from
    let pending = ''
    const flush = (limit: number) => {
      for (const char of pending.split('')) {
        let found = -1
        for (let i = cursor; i < limit; i++) {
          if (source[i] === char) {
            found = i
            break
          }
        }
        if (found >= 0) {
          out.push(found)
          cursor = found + 1
        } else {
          out.push(Math.min(cursor, Math.max(limit - 1, from)))
        }
      }
      pending = ''
    }
    for (const child of Array.from(element.childNodes)) {
      if (child.nodeType === Node.TEXT_NODE) {
        pending += child.textContent ?? ''
        continue
      }
      if (child.nodeType !== Node.ELEMENT_NODE) continue
      const marked = range(child as Element)
      if (!marked) {
        // Rendered without a source range (a component's own markup): text of its parent.
        pending += child.textContent ?? ''
        continue
      }
      const [start, end] = marked
      flush(Math.max(cursor, start))
      walk(child as Element, Math.max(cursor, start), end)
      cursor = Math.max(cursor, end)
    }
    flush(to)
  }
  walk(root, 0, source.length)
  return out
}

/** Characters of `root`'s text before the DOM point (node, offset). */
function textBefore(root: Element, node: Node, offset: number): number {
  const before = document.createRange()
  before.setStart(root, 0)
  before.setEnd(node, offset)
  return before.toString().length
}

/**
 * The source passage a selection inside `root` shows: UTF-16 offsets into `source`, trimmed of
 * surrounding whitespace. `null` when the selection is empty or not inside `root`.
 */
export function sourceRange(root: Element, source: string, selection: Selection | null): { start: number; end: number } | null {
  if (!selection || selection.rangeCount === 0 || selection.isCollapsed) return null
  const selected = selection.getRangeAt(0)
  if (!root.contains(selected.startContainer) || !root.contains(selected.endContainer)) return null
  const map = alignText(root, source)
  if (map.length === 0) return null
  const first = textBefore(root, selected.startContainer, selected.startOffset)
  const last = textBefore(root, selected.endContainer, selected.endOffset)
  if (last <= first) return null
  let start = map[Math.min(first, map.length - 1)]!
  let end = map[Math.min(last, map.length) - 1]! + 1
  while (start < end && /\s/.test(source[start]!)) start++
  while (end > start && /\s/.test(source[end - 1]!)) end--
  return end > start ? { start, end } : null
}

const encoder = new TextEncoder()

/** UTF-8 byte offset of a UTF-16 offset: the server's quote offsets count bytes. */
export function byteOffset(text: string, index: number): number {
  return encoder.encode(text.slice(0, index)).length
}
