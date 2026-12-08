import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { diffWordsWithSpace } from 'diff'
import { ChevronRight, History } from 'lucide-react'
import { useAnswerHistory, type AnswerScope } from '@/api/queries'
import type { AnswerChange, AnswerRevision } from '@/api/schemas'
import { Actor } from '@/components/domain'
import { Badge } from '@/components/ui/badge'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'

/** Unchanged text longer than this is shortened around the changes. */
const CONTEXT = 160

/**
 * Every revision of an Answer, newest first: who made it, when and why, and what it changed in
 * the document as a word diff against the revision before.
 */
export function RevisionHistory({ scope, id }: { scope: AnswerScope; id: string }) {
  const { t } = useTranslation()
  const history = useAnswerHistory(scope, id)
  const revisions = [...(history.data?.revisions ?? [])].reverse()
  const [open, setOpen] = useState<number | null>(null)
  if (history.isPending) return <SkeletonList rows={3} label={t('common.loading')} />
  if (history.isError) return <ErrorState message={errorMessage(history.error, t)} onRetry={() => void history.refetch()} retrying={history.isFetching} />
  if (revisions.length === 0) {
    return <EmptyState compact icon={<History />} title={t('answers.history.none')} />
  }
  const shown = open ?? revisions[0]!.revision
  return (
    <ol className="grid gap-2" aria-label={t('answers.history.title')}>
      {revisions.map((revision, index) => {
        const previous = revisions[index + 1]
        const expanded = shown === revision.revision
        return (
          <li key={revision.revision} className="rounded-lg border bg-surface">
            <button
              type="button"
              aria-expanded={expanded}
              onClick={() => setOpen(expanded ? -1 : revision.revision)}
              className="flex w-full flex-wrap items-center gap-x-2 gap-y-1 px-3 py-2 text-left text-sm hover:bg-surface-2"
            >
              <ChevronRight aria-hidden className={cn('size-3.5 shrink-0 text-fg-subtle transition-transform', expanded && 'rotate-90')} />
              <span className="font-medium">{t('answers.history.revision', { revision: revision.revision })}</span>
              <ChangeLabel change={revision.change} />
              <span className="ml-auto flex items-center gap-2 text-fg-muted">
                <Actor id={revision.by} /> <span aria-hidden>·</span> <RelativeTime value={revision.at} />
              </span>
            </button>
            {expanded && (
              <div className="grid gap-2 border-t px-3 py-2">
                {revision.change.kind === 'turn' && revision.change.turn.instruction && (
                  <p className="text-sm text-fg-muted">
                    <span className="font-medium text-fg">{t('answers.history.asked')}</span> {revision.change.turn.instruction}
                  </p>
                )}
                <WordDiff before={previous?.document} revision={revision} />
              </div>
            )}
          </li>
        )
      })}
    </ol>
  )
}

function ChangeLabel({ change }: { change: AnswerChange }) {
  const { t } = useTranslation()
  switch (change.kind) {
    case 'turn':
      return <Badge tone={change.turn.intent === 'edit' ? 'neutral' : 'accent'}>{t(`answers.intent.${change.turn.intent}`)}</Badge>
    case 'share':
      return <Badge tone="info">{t(`answers.history.change.${change.share.action}`)}</Badge>
    case 'deleted':
      return <Badge tone="danger">{t('answers.history.change.deleted')}</Badge>
    default:
      return <Badge tone="outline">{t(`answers.history.change.${change.kind}`)}</Badge>
  }
}

/** The document's words added and removed since the revision before; the first one in full. */
function WordDiff({ before, revision }: { before?: string; revision: AnswerRevision }) {
  const { t } = useTranslation()
  if (before === undefined) {
    return <p className="max-h-60 overflow-y-auto whitespace-pre-wrap break-words text-sm scrollbar-thin">{revision.document}</p>
  }
  if (before === revision.document) return <p className="text-sm text-fg-muted">{t('answers.history.sameText')}</p>
  const parts = diffWordsWithSpace(before, revision.document)
  return (
    <p className="max-h-96 overflow-y-auto whitespace-pre-wrap break-words text-sm leading-relaxed scrollbar-thin" aria-label={t('answers.history.diff')}>
      {parts.map((part, index) =>
        part.added ? (
          <ins key={index} className="rounded-sm bg-success-soft text-success no-underline">
            <span className="sr-only">{t('answers.history.added')}: </span>
            {part.value}
          </ins>
        ) : part.removed ? (
          <del key={index} className="rounded-sm bg-danger-soft text-danger">
            <span className="sr-only">{t('answers.history.removed')}: </span>
            {part.value}
          </del>
        ) : (
          <span key={index} className="text-fg-muted">
            {shorten(part.value, index === 0, index === parts.length - 1)}
          </span>
        ),
      )}
    </p>
  )
}

/** Unchanged text keeps a little context next to each change. */
function shorten(text: string, first: boolean, last: boolean): string {
  if (text.length <= CONTEXT * 2) return text
  if (first) return `…${text.slice(-CONTEXT)}`
  if (last) return `${text.slice(0, CONTEXT)}…`
  return `${text.slice(0, CONTEXT)} … ${text.slice(-CONTEXT)}`
}
