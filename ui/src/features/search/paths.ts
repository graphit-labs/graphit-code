import type { SearchHit } from '@/api/schemas'
import { answerPath } from '@/features/answers/paths'
import { symbolPath } from '@/features/code/paths'

/** Where a hit opens in the app. */
export function hitPath(hit: SearchHit, query: string): string {
  const id = encodeURIComponent(hit.id)
  switch (hit.kind) {
    case 'task':
      return `/work/tasks/${id}`
    case 'session':
      return `/work/sessions/${id}`
    case 'memory':
      return `/memory/${hit.scope}/${id}`
    case 'answer':
      return answerPath(hit.scope, hit.id)
    case 'knowledge':
      return `/docs/${id}`
    case 'ast':
      return symbolPath(hit.id, query)
  }
}
