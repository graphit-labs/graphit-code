/** A symbol's page. `kind` (its label) lets the server look the key up in one table. */
export function symbolPath(entityKey: string, query?: string, kind?: string) {
  const params = new URLSearchParams()
  if (query) params.set('q', query)
  if (kind) params.set('kind', kind)
  const search = params.size ? `?${params}` : ''
  return `/code/symbol/${encodeURIComponent(entityKey)}${search}`
}
