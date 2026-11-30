import { describe, expect, it } from 'vitest'
import { domainOf, resolveDocLink } from './paths'

const heads = [
  { slug: 'ARCH', title: 'Architecture', updated_at: null, source_path: 'docs/architecture/README.md' },
  { slug: 'UI', title: 'Daemon and web UI', updated_at: null, source_path: 'docs/guides/daemon-and-ui.md' },
  { slug: 'ROOT', title: 'README', updated_at: null, source_path: 'README.md' },
]

describe('docs paths', () => {
  it('groups pages by their folder under docs', () => {
    expect(domainOf('docs/guides/tasks.md')).toBe('guides')
    expect(domainOf('docs/architecture/deep/x.md')).toBe('architecture/deep')
    expect(domainOf('README.md')).toBe('')
    expect(domainOf(null)).toBe('')
  })

  it('keeps links between indexed pages inside the app', () => {
    expect(resolveDocLink('../architecture/README.md', 'docs/guides/daemon-and-ui.md', heads)).toBe('/docs/ARCH')
    expect(resolveDocLink('daemon-and-ui.md#projects', 'docs/guides/tasks.md', heads)).toBe('/docs/UI#projects')
    expect(resolveDocLink('docs/guides/daemon-and-ui.md', 'README.md', heads)).toBe('/docs/UI')
  })

  it('leaves external links, anchors and unknown files alone', () => {
    expect(resolveDocLink('https://example.com', 'README.md', heads)).toBeNull()
    expect(resolveDocLink('#section', 'README.md', heads)).toBeNull()
    expect(resolveDocLink('missing.md', 'README.md', heads)).toBeNull()
    expect(resolveDocLink('javascript:alert(1)', 'README.md', heads)).toBeNull()
  })
})
