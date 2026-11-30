import { useTranslation } from 'react-i18next'
import type { Project } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'

const TONE = { ready: 'success', indexing: 'info', pending: 'neutral', failed: 'danger', offline: 'outline' } as const

export function IndexBadge({ state }: { state: Project['index_state'] }) {
  const { t } = useTranslation()
  return <Badge tone={TONE[state]}>{t(`project.index.${state}`)}</Badge>
}
