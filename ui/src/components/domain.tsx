import { useTranslation } from 'react-i18next'
import { Bot, CheckCircle2, Circle, CircleDashed, CircleSlash, Flag, Lock } from 'lucide-react'
import type { TaskStatus } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { Tooltip } from '@/components/ui/tooltip'
import { cn, shortId } from '@/lib/utils'

/*
 * Small domain pieces shared by Now and Work: statuses, flags, actors.
 */

const STATUS_TONE = { open: 'neutral', in_progress: 'accent', completed: 'success', cancelled: 'outline' } as const
const STATUS_ICON = { open: Circle, in_progress: CircleDashed, completed: CheckCircle2, cancelled: CircleSlash }

export function StatusBadge({ status }: { status: TaskStatus }) {
  const { t } = useTranslation()
  const Icon = STATUS_ICON[status]
  return (
    <Badge tone={STATUS_TONE[status]}>
      <Icon aria-hidden />
      {t(`status.${status}`)}
    </Badge>
  )
}

/** Status as a coloured icon. Labelled for screen readers unless a visible label sits next to it. */
export function StatusIcon({ status, className, decorative = false }: { status: TaskStatus; className?: string; decorative?: boolean }) {
  const { t } = useTranslation()
  const Icon = STATUS_ICON[status]
  const color = { open: 'text-fg-subtle', in_progress: 'text-accent', completed: 'text-success', cancelled: 'text-fg-subtle' }[status]
  return decorative ? (
    <Icon aria-hidden className={cn('size-4 shrink-0', color, className)} />
  ) : (
    <Icon role="img" aria-label={t(`status.${status}`)} className={cn('size-4 shrink-0', color, className)} />
  )
}

export function FlagBadge() {
  const { t } = useTranslation()
  return (
    <Badge tone="warning">
      <Flag aria-hidden />
      {t('task.flagged')}
    </Badge>
  )
}

export function BlockedBadge() {
  const { t } = useTranslation()
  return (
    <Badge tone="danger">
      <Lock aria-hidden />
      {t('task.blocked')}
    </Badge>
  )
}

/**
 * Who did something. The daemon only knows actor ids (ULIDs) today, so this shows a short,
 * stable tag; the full id is in the tooltip.
 */
export function Actor({ id, className }: { id?: string | null; className?: string }) {
  const { t } = useTranslation()
  if (!id) return <span className={cn('text-fg-subtle', className)}>{t('actor.nobody')}</span>
  return (
    <Tooltip content={<span className="font-mono">{id}</span>}>
      <span className={cn('inline-flex min-w-0 items-center gap-1 text-fg-muted', className)}>
        <Bot aria-hidden className="size-3.5 shrink-0" />
        <span className="truncate">
          {t('actor.agent')} <span className="font-mono text-xs">·{shortId(id)}</span>
        </span>
      </span>
    </Tooltip>
  )
}
