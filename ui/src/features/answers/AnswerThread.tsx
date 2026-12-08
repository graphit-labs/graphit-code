import { useEffect, useRef, type FormEvent, type ReactNode, type RefObject } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { ArrowRightLeft, Loader2, Send, Wrench, X } from 'lucide-react'
import { useRefine, type AnswerScope, type RefineRequest } from '@/api/queries'
import { REFINE_INTENTS, type Answer, type AnswerThreadEntry, type AnswerTurn, type RefineIntent, type RefineStatus } from '@/api/schemas'
import { Actor } from '@/components/domain'
import { Markdown } from '@/components/markdown'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/input'
import { RelativeTime } from '@/components/ui/relative-time'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { ErrorState } from '@/components/ui/states'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { byteOffset } from '@/lib/source-offsets'
import { OriginBadge } from './labels'
import { useRefineStream } from './refineStream'
import { INTENT_ICON } from './intents'
import type { Passage } from './SelectionMenu'

/** What the next refinement asks: an intent, the selected passage (if any) and the words. */
export type Draft = { intent: RefineIntent; passage?: Passage; instruction: string }
/** A refinement started from this page, until its turn shows in the stored thread. */
export type Job = { status: RefineStatus; request: Omit<RefineRequest, 'quote'> & { passage?: Passage } }

/**
 * The conversation around an Answer: the question, then every refinement (what was asked, about
 * which passage, the agent's reply and the revision it made), edits, shares and unshares. The
 * composer at the bottom asks for the next refinement.
 */
export function AnswerThread({
  answer,
  scope,
  thread,
  draft,
  onDraft,
  jobs,
  onJob,
  composer,
  canRefine,
}: {
  answer: Answer
  scope: AnswerScope
  thread: AnswerThreadEntry[]
  draft: Draft
  onDraft: (draft: Draft) => void
  jobs: Job[]
  onJob: (job: Job) => void
  composer: RefObject<HTMLTextAreaElement | null>
  canRefine: boolean
}) {
  const { t } = useTranslation()
  const stored = new Set(thread.flatMap((entry) => (entry.kind === 'turn' ? [entry.turn.turn_id] : [])))
  const pending = jobs.filter((job) => !stored.has(job.status.turn_id))
  const running = pending.some((job) => job.status.state === 'running')
  return (
    <section aria-labelledby="answer-thread" className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <h2 id="answer-thread" className="text-sm font-semibold uppercase tracking-wide text-fg-muted">
        {t('answers.thread.title')}
      </h2>
      <ol className="grid grid-cols-[minmax(0,1fr)] gap-4" aria-label={t('answers.thread.title')} aria-live="polite">
        {thread.map((entry) => (
          <li key={`${entry.kind}-${entry.revision}`}>
            <Entry entry={entry} />
          </li>
        ))}
        {pending.map((job) => (
          <li key={job.status.turn_id}>
            <PendingTurn job={job} />
          </li>
        ))}
      </ol>
      {canRefine ? (
        <Composer answer={answer} scope={scope} draft={draft} onDraft={onDraft} onJob={onJob} composer={composer} busy={running} />
      ) : (
        <p className="rounded-md bg-surface-2 px-3 py-2 text-sm text-fg-muted">{t('answers.thread.noRefine')}</p>
      )}
    </section>
  )
}

function Meta({ by, at, children }: { by: string; at: number; children?: ReactNode }) {
  return (
    <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-fg-muted">
      <Actor id={by} /> <span aria-hidden>·</span> <RelativeTime value={at} />
      {children}
    </p>
  )
}

function Entry({ entry }: { entry: AnswerThreadEntry }) {
  const { t } = useTranslation()
  switch (entry.kind) {
    case 'question':
      return (
        <div className="grid gap-1.5">
          <Meta by={entry.by} at={entry.at}>
            <OriginBadge origin={entry.origin} />
          </Meta>
          <p className="whitespace-pre-wrap break-words rounded-lg bg-accent-soft px-3 py-2 text-accent-soft-fg">
            <span className="sr-only">{t('answers.thread.question')}: </span>
            {entry.question}
          </p>
          {entry.origin.kind === 'live' && (
            <Link to={`/live/${encodeURIComponent(entry.origin.live_session_id)}`} className="text-sm text-accent hover:underline">
              {t('answers.thread.openLive')}
            </Link>
          )}
        </div>
      )
    case 'turn':
      return <Turn turn={entry.turn} by={entry.by} at={entry.at} />
    case 'share':
      return (
        <p className="flex flex-wrap items-center gap-2 rounded-md border border-dashed px-3 py-2 text-sm text-fg-muted">
          <ArrowRightLeft aria-hidden className="size-4" />
          {t(`answers.thread.${entry.share.action}`)} <Actor id={entry.by} /> <span aria-hidden>·</span> <RelativeTime value={entry.at} />
        </p>
      )
  }
}

function Asked({ intent, quote, instruction }: { intent: AnswerTurn['intent']; quote?: string | null; instruction: string }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-1.5 rounded-lg bg-accent-soft px-3 py-2 text-accent-soft-fg">
      <Badge tone="accent" className="justify-self-start bg-surface/60">
        {t(`answers.intent.${intent}`)}
      </Badge>
      {quote && <blockquote className="line-clamp-4 border-l-2 border-accent/50 pl-2 text-sm italic">{quote}</blockquote>}
      {instruction && <p className="whitespace-pre-wrap break-words">{instruction}</p>}
    </div>
  )
}

function Turn({ turn, by, at }: { turn: AnswerTurn; by: string; at: number }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-1.5">
      <Meta by={by} at={at} />
      <Asked intent={turn.intent} quote={turn.quote?.text} instruction={turn.instruction} />
      {turn.reply && <Markdown className="text-base">{turn.reply}</Markdown>}
      <p className="text-sm text-fg-muted">{t('answers.thread.madeRevision', { revision: turn.to_revision })}</p>
    </div>
  )
}

/** A refinement in progress: what was asked, then the agent's steps as they stream in. */
function PendingTurn({ job }: { job: Job }) {
  const { t } = useTranslation()
  const progress = useRefineStream(job.status.turn_id, job.status)
  const client = useQueryClient()
  const toast = useToast()
  const status = progress.status ?? job.status
  const done = status.state !== 'running'
  const { state, revision } = status
  // The new revision is stored: read the Answer, its thread and history again.
  useEffect(() => {
    if (state !== 'completed') return
    void client.invalidateQueries({ queryKey: ['answers'] })
    toast({ tone: 'success', title: t('answers.refine.done', { revision }) })
  }, [state, revision, client, toast, t])
  const text = progress.events.flatMap((event) => (event.data.type === 'text' ? [event.data.text] : [])).join('')
  const tools = progress.events.flatMap((event) => (event.data.type === 'tool_use' ? [event.data] : []))
  const refined = progress.events.find((event) => event.data.type === 'refined')?.data
  const reply = status.reply ?? (refined?.type === 'refined' ? refined.reply : undefined)
  const error = status.error?.code ?? progress.events.flatMap((event) => (event.data.type === 'error' ? [event.data.code] : [])).at(-1)
  return (
    <div className="grid gap-1.5">
      <Asked intent={job.request.intent} quote={job.request.passage?.text} instruction={job.request.instruction} />
      {tools.map((tool) => (
        <p key={tool.tool_call_id} className="flex items-center gap-2 text-sm text-fg-muted">
          <Wrench aria-hidden className="size-3.5" />
          {t(`live.tools.${tool.title.replace(/^graphit_/, '')}`, { defaultValue: tool.title })}
        </p>
      ))}
      {reply ? <Markdown className="text-base">{reply}</Markdown> : text && !done ? <Markdown className="text-base">{text}</Markdown> : null}
      {progress.problem === 'gone' ? (
        <ErrorState compact message={t('answers.refine.gone')} />
      ) : status.state === 'failed' ? (
        <ErrorState compact title={t('answers.refine.failed')} message={t(`answers.refine.errors.${error ?? 'unknown'}`, { defaultValue: status.error?.message ?? t('answers.refine.errors.unknown') })} />
      ) : status.state === 'completed' ? (
        <p className="text-sm text-fg-muted">{t('answers.thread.madeRevision', { revision: status.revision })}</p>
      ) : (
        <p className="flex items-center gap-2 text-sm text-fg-muted">
          <Loader2 aria-hidden className="size-4 motion-safe:animate-spin" />
          {t('answers.refine.working')}
        </p>
      )}
    </div>
  )
}

function Composer({
  answer,
  scope,
  draft,
  onDraft,
  onJob,
  composer,
  busy,
}: {
  answer: Answer
  scope: AnswerScope
  draft: Draft
  onDraft: (draft: Draft) => void
  onJob: (job: Job) => void
  composer: RefObject<HTMLTextAreaElement | null>
  busy: boolean
}) {
  const { t } = useTranslation()
  const refine = useRefine()
  const form = useRef<HTMLFormElement>(null)
  const submit = (event: FormEvent) => {
    event.preventDefault()
    const instruction = draft.instruction.trim()
    if (!instruction || busy || refine.isPending) return
    const { passage } = draft
    const request: RefineRequest = {
      id: answer.id,
      scope,
      revision: answer.revision,
      intent: draft.intent,
      instruction,
      ...(passage
        ? { quote: { text: passage.text, start: byteOffset(answer.document, passage.start), end: byteOffset(answer.document, passage.end) } }
        : {}),
    }
    refine.mutate(request, {
      onSuccess: (status) => {
        onJob({ status, request: { ...request, passage } })
        onDraft({ intent: draft.intent, instruction: '' })
      },
    })
  }
  return (
    <form ref={form} onSubmit={submit} className="grid gap-2 rounded-lg border bg-surface p-3" aria-label={t('answers.composer.label')}>
      <Segmented aria-label={t('answers.composer.intent')} value={draft.intent} onValueChange={(intent) => onDraft({ ...draft, intent: intent as RefineIntent })} className="w-full">
        {REFINE_INTENTS.map((intent) => {
          const Icon = INTENT_ICON[intent]
          return (
            <SegmentedItem key={intent} value={intent} className="flex-1 justify-center">
              <Icon aria-hidden />
              {t(`answers.intent.${intent}`)}
            </SegmentedItem>
          )
        })}
      </Segmented>
      {draft.passage ? (
        <div className="flex items-start gap-2 rounded-md bg-surface-2 px-2 py-1.5 text-sm">
          <blockquote className="line-clamp-3 min-w-0 flex-1 italic text-fg-muted">
            <span className="sr-only">{t('answers.composer.passage')}: </span>
            {draft.passage.text}
          </blockquote>
          <Button size="icon-sm" variant="ghost" aria-label={t('answers.composer.dropPassage')} onClick={() => onDraft({ ...draft, passage: undefined })}>
            <X />
          </Button>
        </div>
      ) : (
        <p className="text-sm text-fg-muted">{t('answers.composer.whole')}</p>
      )}
      <label htmlFor="answer-instruction" className="sr-only">
        {t('answers.composer.instruction')}
      </label>
      <Textarea
        id="answer-instruction"
        ref={composer}
        rows={3}
        value={draft.instruction}
        placeholder={t(`answers.composer.hint.${draft.intent}`)}
        onChange={(e) => onDraft({ ...draft, instruction: e.target.value })}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) form.current?.requestSubmit()
        }}
      />
      {refine.isError && <ErrorState compact message={errorMessage(refine.error, t)} />}
      <div className="flex items-center justify-end gap-2">
        {busy && <span className="text-sm text-fg-muted">{t('answers.composer.busy')}</span>}
        <Button type="submit" size="sm" variant="primary" disabled={busy || refine.isPending || !draft.instruction.trim()}>
          <Send />
          {t('answers.composer.send')}
        </Button>
      </div>
    </form>
  )
}
