import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { AlertCircle, GitCommitHorizontal, Gavel, Lightbulb, MessageSquare, Pencil, Plus } from 'lucide-react'
import type { SessionRecord, TaskRecord } from '@/api/schemas'
import { Actor } from '@/components/domain'
import { Badge } from '@/components/ui/badge'
import { RelativeTime } from '@/components/ui/relative-time'
import { cn } from '@/lib/utils'

type History = NonNullable<TaskRecord['history']>[number]
type Comment = NonNullable<TaskRecord['comments']>[number]
type Entry = { at: number; kind: 'history'; item: History } | { at: number; kind: 'comment'; item: Comment }

const COMMENT_STYLE = {
  note: { icon: MessageSquare, tone: 'neutral' },
  decision: { icon: Gavel, tone: 'accent' },
  problem: { icon: AlertCircle, tone: 'danger' },
  lesson: { icon: Lightbulb, tone: 'info' },
  knowledge: { icon: Lightbulb, tone: 'info' },
} as const

// Internal bookkeeping fields that mean nothing to a reader.
const HIDDEN_FIELDS = new Set(['revision', 'references'])

/** Notes and changes, newest first, in plain words. */
export function Activity({ record }: { record: TaskRecord | SessionRecord }) {
  const { t } = useTranslation()
  const comments = 'comments' in record ? (record.comments ?? []) : []
  const entries: Entry[] = [
    ...comments.map((item) => ({ at: item.at, kind: 'comment' as const, item })),
    // "comment" history entries duplicate the comments themselves.
    ...(record.history ?? []).filter((h) => h.kind !== 'comment').map((item) => ({ at: item.at, kind: 'history' as const, item })),
  ].sort((a, b) => b.at - a.at)

  if (entries.length === 0) return <p className="text-sm text-fg-muted">{t('activity.none')}</p>

  return (
    <ol className="relative grid gap-4 before:absolute before:bottom-2 before:left-[11px] before:top-2 before:w-px before:bg-border">
      {entries.map((entry, i) =>
        entry.kind === 'comment' ? (
          <CommentEntry key={`c-${entry.item.id}`} comment={entry.item} />
        ) : (
          <HistoryEntry key={`h-${i}-${entry.at}`} entry={entry.item} />
        ),
      )}
    </ol>
  )
}

function Dot({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <span className={cn('relative z-10 flex size-6 shrink-0 items-center justify-center rounded-full border bg-surface [&_svg]:size-3', className)}>
      {children}
    </span>
  )
}

function CommentEntry({ comment }: { comment: Comment }) {
  const { t } = useTranslation()
  const style = COMMENT_STYLE[comment.kind]
  const Icon = style.icon
  return (
    <li className="flex gap-3">
      <Dot className="text-fg-muted">
        <Icon aria-hidden />
      </Dot>
      <div className="min-w-0 flex-1 rounded-lg border bg-surface p-3">
        <div className="mb-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm">
          <Badge tone={style.tone}>{t(`note.kinds.${comment.kind}`)}</Badge>
          <Actor id={comment.actor} />
          <RelativeTime value={comment.at} className="text-fg-muted" />
        </div>
        <p className="whitespace-pre-wrap break-words">{comment.body}</p>
      </div>
    </li>
  )
}

function HistoryEntry({ entry }: { entry: History }) {
  const { t } = useTranslation()
  const fields = (entry.fields_changed ?? []).filter((f) => !HIDDEN_FIELDS.has(f))
  const Icon = entry.kind === 'created' ? Plus : entry.kind === 'commit_updated' ? GitCommitHorizontal : Pencil
  const what =
    entry.kind === 'created'
      ? t('activity.created')
      : entry.kind === 'updated' && fields.length > 0
        ? t('activity.changed', { fields: fields.map((f) => t(`fields.${f}`, { defaultValue: f })).join(', ') })
        : t(`activity.kinds.${entry.kind}`, { defaultValue: t('activity.updated') })
  return (
    <li className="flex items-center gap-3 text-sm">
      <Dot className="text-fg-subtle">
        <Icon aria-hidden />
      </Dot>
      <p className="min-w-0 flex-1 text-fg-muted">
        <Actor id={entry.actor} /> {what} · <RelativeTime value={entry.at} />
      </p>
    </li>
  )
}
