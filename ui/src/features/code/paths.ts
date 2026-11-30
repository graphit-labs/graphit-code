export function symbolPath(entityKey: string, query?: string) {
  const search = query ? `?q=${encodeURIComponent(query)}` : ''
  return `/code/symbol/${encodeURIComponent(entityKey)}${search}`
}
