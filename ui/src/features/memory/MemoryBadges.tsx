import { useTranslation } from 'react-i18next'
import { Pin, Star } from 'lucide-react'
import type { Memory } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'

/** Mandatory and important as clear badges, then the kind of memory. */
export function MemoryBadges({ memory, compact = false }: { memory: Memory; compact?: boolean }) {
  const { t } = useTranslation()
  const { mandatory, important, classification } = memory.attributes
  return (
    <>
      {mandatory && (
        <Badge tone="accent">
          <Pin aria-hidden />
          {t('memory.marker.mandatory')}
        </Badge>
      )}
      {important && (
        <Badge tone="warning">
          <Star aria-hidden />
          {t('memory.marker.important')}
        </Badge>
      )}
      {classification && <Badge tone="outline">{t(`memory.class.${classification}`)}</Badge>}
      {!compact && memory.tags.map((tag) => <Badge key={tag}>#{tag}</Badge>)}
    </>
  )
}
