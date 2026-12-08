import type { AnswerScope } from '@/api/queries'

/** The list of Answers: Mine (personal) or Shared (the project's). */
export function answersPath(scope: AnswerScope, query?: string) {
  const params = new URLSearchParams()
  if (scope === 'project') params.set('tab', 'shared')
  if (query) params.set('q', query)
  const search = params.toString()
  return `/answers${search ? `?${search}` : ''}`
}

export function answerPath(scope: AnswerScope, id: string) {
  return `/answers/${scope}/${encodeURIComponent(id)}`
}
