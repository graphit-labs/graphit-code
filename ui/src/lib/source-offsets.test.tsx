import { describe, expect, it } from 'vitest'
import { render } from '@testing-library/react'
import { Markdown } from '@/components/markdown'
import { byteOffset, sourceRange } from './source-offsets'

const SOURCE = `Retries — scheduled

Failed deliveries are retried **three times**, see [the worker](https://example.com/worker).

- Reads \`retry_policy\`.
- Marks it *dead*.
`

function select(root: Element, text: string, occurrence = 0): Selection {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  const nodes: Text[] = []
  for (let node = walker.nextNode(); node; node = walker.nextNode()) nodes.push(node as Text)
  const full = nodes.map((node) => node.data).join('')
  let at = -1
  for (let i = 0; i <= occurrence; i++) at = full.indexOf(text, at + 1)
  if (at < 0) throw new Error(`"${text}" is not rendered`)
  const point = (offset: number): [Text, number] => {
    for (const node of nodes) {
      if (offset <= node.data.length) return [node, offset]
      offset -= node.data.length
    }
    throw new Error('out of range')
  }
  const range = document.createRange()
  range.setStart(...point(at))
  range.setEnd(...point(at + text.length))
  const selection = window.getSelection()!
  selection.removeAllRanges()
  selection.addRange(range)
  return selection
}

function rendered() {
  const { container } = render(<Markdown sourceOffsets>{SOURCE}</Markdown>)
  return container.querySelector('.markdown') ?? container
}

describe('source offsets', () => {
  it('marks rendered elements with the source range they came from', () => {
    const root = rendered()
    const strong = root.querySelector('strong')!
    expect(SOURCE.slice(Number(strong.dataset.srcStart), Number(strong.dataset.srcEnd))).toBe('**three times**')
    const code = root.querySelector('code')!
    expect(SOURCE.slice(Number(code.dataset.srcStart), Number(code.dataset.srcEnd))).toBe('`retry_policy`')
  })

  it('maps a selection inside formatting to the text it shows', () => {
    const root = rendered()
    const range = sourceRange(root, SOURCE, select(root, 'three times'))!
    expect(SOURCE.slice(range.start, range.end)).toBe('three times')
  })

  it('maps a selection across formatting and links to the markdown that renders it', () => {
    const root = rendered()
    const range = sourceRange(root, SOURCE, select(root, 'retried three times, see the worker'))!
    expect(SOURCE.slice(range.start, range.end)).toBe('retried **three times**, see [the worker')
  })

  it('maps list items and inline code', () => {
    const root = rendered()
    const range = sourceRange(root, SOURCE, select(root, 'retry_policy.'))!
    expect(SOURCE.slice(range.start, range.end)).toBe('retry_policy`.')
    const dead = sourceRange(root, SOURCE, select(root, 'dead'))!
    expect(SOURCE.slice(dead.start, dead.end)).toBe('dead')
  })

  it('returns nothing for an empty selection', () => {
    const root = rendered()
    const selection = select(root, 'dead')
    selection.collapseToStart()
    expect(sourceRange(root, SOURCE, selection)).toBeNull()
  })

  it('counts UTF-8 bytes, as the server does', () => {
    expect(byteOffset(SOURCE, SOURCE.indexOf('scheduled'))).toBe(SOURCE.indexOf('scheduled') + 2)
    expect(byteOffset('abc', 2)).toBe(2)
  })
})
