import { useTranslation } from 'react-i18next'
import { Bot, CheckCircle2, Circle, CircleDashed, CircleSlash, CircleUser, Flag, Lock, User } from 'lucide-react'
import { useActor, useAgentsOf } from '@/api/actors'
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

/** Who did something: a name and whether it is a person or an agent, from the server's actor map. */
export function Actor({ id, className }: { id?: string | null; className?: string }) {
  const { t } = useTranslation()
  const known = useActor(id)
  const person = useAgentsOf(id)
  if (!id) return <span className={cn('text-fg-subtle', className)}>{t('actor.nobody')}</span>
  const info = known ?? (person ? { kind: 'agent' as const, name: t('actor.agentsOf', { name: person }) } : undefined)
  const Icon = info?.kind === 'person' ? User : info?.kind === 'agent' ? Bot : CircleUser
  const name = known?.kind === 'agent' && known.name === 'Local agents' ? t('actor.localAgents') : info?.name
  return (
    <Tooltip
      content={
        <span>
          {info ? t(`actor.kind.${info.kind}`) : t('actor.kind.unknown')} · <span className="font-mono">{shortId(id, 8)}</span>
        </span>
      }
    >
      <span className={cn('inline-flex min-w-0 items-center gap-1 text-fg-muted', className)}>
        <Icon aria-hidden className="size-3.5 shrink-0" />
        <span className="truncate">{name ?? `${t('actor.kind.unknown')} ·${shortId(id)}`}</span>
      </span>
    </Tooltip>
  )
}
