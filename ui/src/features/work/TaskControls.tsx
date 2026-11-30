import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ChevronDown, Flag, Loader2 } from 'lucide-react'
import { useFeature, useSaveTask } from '@/api/queries'
import type { TaskStatus } from '@/api/schemas'
import { FlagBadge, StatusBadge, StatusIcon } from '@/components/domain'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'

const STATUSES: TaskStatus[] = ['open', 'in_progress', 'completed', 'cancelled']

/** Status picker for one task. Cancelling asks first, other changes apply at once with Undo. */
export function StatusMenu(props: { id: string; title: string; status: TaskStatus; size?: 'sm' | 'md' }) {
  // Without task writes (Broker accounts) the status is shown, not offered as a choice.
  return useFeature('task_write') ? <StatusChoice {...props} /> : <StatusBadge status={props.status} />
}

function StatusChoice({ id, title, status, size = 'md' }: { id: string; title: string; status: TaskStatus; size?: 'sm' | 'md' }) {
  const { t } = useTranslation()
  const save = useSaveTask()
  const toast = useToast()
  const [confirm, setConfirm] = useState(false)

  const apply = (next: TaskStatus, undo = true) =>
    save.mutate(
      { id, status: next },
      {
        onSuccess: () =>
          toast({
            title: t('task.statusChanged', { status: t(`status.${next}`) }),
            description: title,
            action: undo ? { label: t('common.undo'), onClick: () => apply(status, false) } : undefined,
          }),
        onError: (error) => toast({ tone: 'danger', title: t('task.statusFailed'), description: errorMessage(error, t) }),
      },
    )

  const choose = (value: string) => {
    const next = value as TaskStatus
    if (next === status) return
    if (next === 'cancelled') setConfirm(true)
    else apply(next)
  }

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            variant="secondary"
            size={size}
            disabled={save.isPending}
            aria-label={t('task.changeStatus', { status: t(`status.${status}`) })}
            className={cn('gap-1.5', size === 'sm' && 'w-36 justify-start px-2 [&>span]:flex-1 [&>span]:text-left')}
          >
            {save.isPending ? <Loader2 className="motion-safe:animate-spin" /> : <StatusIcon status={status} decorative />}
            <span>{t(`status.${status}`)}</span>
            <ChevronDown className="text-fg-muted" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuLabel>{t('task.setStatus')}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={status} onValueChange={choose}>
            {STATUSES.map((value) => (
              <DropdownMenuRadioItem key={value} value={value}>
                <StatusIcon status={value} decorative />
                {t(`status.${value}`)}
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuContent>
      </DropdownMenu>
      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title={t('task.cancelTitle')}
        impact={
          <>
            <p className="font-medium text-fg">{title}</p>
            <p className="mt-2">{t('task.cancelImpact')}</p>
          </>
        }
        confirmLabel={t('task.cancelConfirm')}
        pending={save.isPending}
        onConfirm={() => {
          setConfirm(false)
          apply('cancelled')
        }}
      />
    </>
  )
}

/** Flag toggle: marks a task as needing a human. */
export function FlagToggle(props: { id: string; title: string; flagged: boolean; compact?: boolean }) {
  if (!useFeature('task_write')) return props.flagged ? <FlagBadge /> : null
  return <FlagButton {...props} />
}

function FlagButton({ id, title, flagged, compact = false }: { id: string; title: string; flagged: boolean; compact?: boolean }) {
  const { t } = useTranslation()
  const save = useSaveTask()
  const toast = useToast()
  const set = (value: boolean, undo = true) =>
    save.mutate(
      { id, flagged: value },
      {
        onSuccess: () =>
          toast({
            title: value ? t('task.flaggedToast') : t('task.unflaggedToast'),
            description: title,
            action: undo ? { label: t('common.undo'), onClick: () => set(!value, false) } : undefined,
          }),
        onError: (error) => toast({ tone: 'danger', title: t('task.flagFailed'), description: errorMessage(error, t) }),
      },
    )
  const label = flagged ? t('task.unflag') : t('task.flag')
  return (
    <Button
      variant={flagged ? 'soft' : 'secondary'}
      size={compact ? 'icon-sm' : 'md'}
      aria-pressed={flagged}
      aria-label={compact ? label : undefined}
      title={compact ? label : undefined}
      disabled={save.isPending}
      onClick={() => set(!flagged)}
      className={cn(flagged && 'bg-warning-soft text-warning hover:bg-warning-soft/70')}
    >
      <Flag className={cn(flagged && 'fill-current')} />
      {!compact && (flagged ? t('task.flagged') : t('task.flag'))}
    </Button>
  )
}
