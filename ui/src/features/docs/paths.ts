import type { KnowledgeHead } from '@/api/schemas'

/** A page's domain is its folder under the docs root: `docs/guides/x.md` → `guides`. Root pages have none. */
export function domainOf(sourcePath: string | null | undefined): string {
  if (!sourcePath) return ''
  const parts = sourcePath.split('/').slice(0, -1)
  if (parts[0] === 'docs') parts.shift()
  return parts.join('/')
}

function normalize(path: string): string {
  const out: string[] = []
  for (const part of path.split('/')) {
    if (part === '..') out.pop()
    else if (part && part !== '.') out.push(part)
  }
  return out.join('/')
}

/**
 * Maps a markdown link to an app route when it points at another indexed page.
 * Relative links resolve against the current page's file; anchors are kept.
 */
export function resolveDocLink(href: string, from: string | null | undefined, heads: KnowledgeHead[]): string | null {
  if (!href || /^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith('#') || href.startsWith('//')) return null
  const [path = '', anchor] = href.split('#')
  const base = from ? from.split('/').slice(0, -1).join('/') : ''
  const target = normalize(path.startsWith('/') ? path : `${base}/${path}`)
  const head = heads.find((h) => h.source_path === target)
  if (!head) return null
  return `/docs/${encodeURIComponent(head.slug)}${anchor ? `#${anchor}` : ''}`
}
