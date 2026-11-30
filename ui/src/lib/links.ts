/**
 * Citations from Live answers: `graphit:<kind>/<project id>/<rest>` links into the app.
 * `?project=` switches the header project before the page opens.
 */
export function citationRoute(href: string): string | null {
  const match = /^graphit:(symbol|file|doc|memory|task|session)\/([^/]+)\/(.+)$/.exec(href)
  if (!match) return null
  const [, kind, project, rest] = match as unknown as [string, string, string, string]
  const withProject = (path: string) => (project === 'user' ? path : `${path}${path.includes('?') ? '&' : '?'}project=${encodeURIComponent(project)}`)
  switch (kind) {
    case 'symbol':
      return withProject(`/code/symbol/${encodeURIComponent(decodeURIComponent(rest))}`)
    case 'file': {
      const path = rest.split('#')[0] ?? rest
      return withProject(`/code?q=${encodeURIComponent(path.split('/').pop() ?? path)}`)
    }
    case 'doc':
      return withProject(`/docs/${encodeURIComponent(decodeURIComponent(rest))}`)
    case 'memory':
      return project === 'user' ? `/memory/user/${rest}` : withProject(`/memory/project/${rest}`)
    case 'task':
      return withProject(`/work/tasks/${rest}`)
    case 'session':
      return withProject(`/work/sessions/${rest}`)
    default:
      return null
  }
}
