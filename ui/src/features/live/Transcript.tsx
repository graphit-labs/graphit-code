import { useEffect, useState, type FormEvent } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Brain, ChevronRight, CircleStop, Hourglass, Loader2, MessageSquareText, Send, Wrench, X } from 'lucide-react'
import { useLiveActions } from '@/api/queries'
import type { LiveEvent, LiveEventData } from '@/api/schemas'
import { Markdown } from '@/components/markdown'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Textarea } from '@/components/ui/input'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'
import { useLiveStream } from './stream'

type ToolUse = Extract<LiveEventData, { type: 'tool_use' }>
type ToolResult = Extract<LiveEventData, { type: 'tool_result' }>

/** One session: its questions, the agent's steps and answers, and the follow-up box. */
export function Transcript({ id }: { id: string }) {
  const { t } = useTranslation()
  const [attempt, setAttempt] = useState(0)
  const { session, events, problem } = useLiveStream(id, attempt)
  const [closing, setClosing] = useState(false)
  const { cancel, close } = useLiveActions()
  const client = useQueryClient()
  const state = session?.state
  // The list of searches shows each one's state; refresh it as this one changes.
  useEffect(() => {
    if (state) void client.invalidateQueries({ queryKey: ['live', 'sessions'] })
  }, [state, client])

  if (problem === 'gone') {
    return (
      <EmptyState icon={<Hourglass />} title={t('live.gone.title')} action={<Button asChild size="sm"><Link to="/live">{t('live.new')}</Link></Button>}>
        {t('live.gone.body')}
      </EmptyState>
    )
  }
  if (problem === 'failed') return <ErrorState message={t('live.loadFailed')} onRetry={() => setAttempt((n) => n + 1)} />
  if (!session) return <SkeletonList rows={6} label={t('common.loading')} />

  const running = session.state === 'running' || session.state === 'preparing'
  const closed = session.state === 'closed'
  const results = new Map(events.flatMap((e) => (e.data.type === 'tool_result' ? [[e.data.tool_call_id, e.data] as const] : [])))
  return (
    <article className="grid grid-cols-[minmax(0,1fr)] gap-5">
      <header className="flex flex-wrap items-start gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 basis-60">
          <h2 className="break-words text-lg font-semibold">{session.title ?? t('live.untitled')}</h2>
          <p className="mt-1 flex flex-wrap gap-1.5 text-sm text-fg-muted">
            {session.artifacts.map((a) => (
              <Badge key={`${a.project_id}:${a.id}`} tone="outline">
                {a.id}
              </Badge>
            ))}
            <span>
              {t(`live.agents.${session.binding}`, { defaultValue: session.binding })} · {session.model || t('agent.modelDefault')}
            </span>
          </p>
        </div>
        <div className="flex gap-2">
          {running && (
            <Button size="sm" variant="secondary" disabled={cancel.isPending} onClick={() => cancel.mutate(session.id)}>
              <CircleStop />
              {t('live.cancel')}
            </Button>
          )}
          {!closed && (
            <Button size="sm" variant="ghost" onClick={() => setClosing(true)}>
              <X />
              {t('live.close')}
            </Button>
          )}
        </div>
      </header>

      <ol className="grid grid-cols-[minmax(0,1fr)] gap-4" aria-live="polite" aria-busy={running}>
        {events.map((event) => (
          <Step key={event.sequence} event={event} result={event.data.type === 'tool_use' ? results.get(event.data.tool_call_id) : undefined} binding={session.binding} />
        ))}
        {running && (
          <li className="flex items-center gap-2 text-sm text-fg-muted">
            <Loader2 aria-hidden className="size-4 motion-safe:animate-spin" />
            {t('live.working')}
          </li>
        )}
      </ol>

      {closed ? (
        <p className="rounded-md bg-surface-2 px-3 py-2 text-sm text-fg-muted">{t('live.closed')}</p>
      ) : (
        <FollowUp id={session.id} disabled={running} />
      )}
      <ConfirmDialog
        open={closing}
        onOpenChange={setClosing}
        title={t('live.closeTitle')}
        impact={t('live.closeImpact')}
        confirmLabel={t('live.close')}
        tone="primary"
        pending={close.isPending}
        onConfirm={() =>
          close.mutate(session.id, {
            onSuccess: () => {
              setClosing(false)
              setAttempt((n) => n + 1)
            },
          })
        }
      />
    </article>
  )
}

function Step({ event, result, binding }: { event: LiveEvent; result?: ToolResult; binding: string }) {
  const { t } = useTranslation()
  const data = event.data
  switch (data.type) {
    case 'prompt':
      return (
        <li className="max-w-[85%] justify-self-end whitespace-pre-wrap break-words rounded-lg bg-accent-soft px-3 py-2 text-accent-soft-fg">
          <span className="sr-only">{t('live.you')}: </span>
          {data.text}
        </li>
      )
    case 'text':
      return (
        <li>
          <Markdown className="text-base">{data.text}</Markdown>
        </li>
      )
    case 'thinking':
      return (
        <li>
          <details className="group text-sm text-fg-muted">
            <summary className="flex cursor-pointer list-none items-center gap-1.5">
              <ChevronRight aria-hidden className="size-3.5 transition-transform group-open:rotate-90" />
              <Brain aria-hidden className="size-3.5" />
              {t('live.thinking')}
            </summary>
            <p className="mt-1 whitespace-pre-wrap break-words pl-5">{data.text}</p>
          </details>
        </li>
      )
    case 'tool_use':
      return <ToolStep use={data} result={result} />
    case 'error':
      return (
        <li>
          <ErrorState compact title={t('live.failed')} message={t(`live.errors.${data.code}`, { defaultValue: t('live.errors.native'), agent: t(`live.agents.${binding}`, { defaultValue: binding }) })} />
        </li>
      )
    case 'turn_done':
      return data.outcome === 'cancelled' ? <li className="text-sm text-fg-muted">{t('live.cancelled')}</li> : null
    case 'prep':
      return <li className="text-sm text-fg-muted">{data.message}</li>
    case 'answer':
      // The completed turn is kept as one of the asker's Answers.
      return data.saved && data.answer_id ? (
        <li>
          <Link to={`/answers/user/${encodeURIComponent(data.answer_id)}`} className="inline-flex items-center gap-1.5 text-sm font-medium text-accent hover:underline">
            <MessageSquareText aria-hidden className="size-4" />
            {t('live.savedAsAnswer')}
          </Link>
        </li>
      ) : (
        <li className="text-sm text-fg-muted">{t('live.answerNotSaved')}</li>
      )
    default:
      return null
  }
}

/** A tool call in words ("Searched code for “retry” in aster-delivery"), with its result on demand. */
function ToolStep({ use, result }: { use: ToolUse; result?: ToolResult }) {
  const { t } = useTranslation()
  const input = (use.input ?? {}) as Record<string, unknown>
  const name = use.title.replace(/^graphit_/, '')
  const subject = ['query', 'text', 'question', 'slug', 'id', 'entity', 'path', 'kind'].map((k) => input[k]).find((v) => typeof v === 'string') as string | undefined
  const label = t(`live.tools.${name}`, { defaultValue: name.replaceAll('_', ' ') })
  const output = result ? resultText(result.output) : ''
  return (
    <li>
      <details className="group rounded-md border bg-surface">
        <summary className="flex min-h-9 cursor-pointer list-none items-center gap-2 px-3 py-1.5 text-sm">
          <ChevronRight aria-hidden className="size-3.5 shrink-0 text-fg-subtle transition-transform group-open:rotate-90" />
          <Wrench aria-hidden className={cn('size-3.5 shrink-0', result?.is_error ? 'text-danger' : 'text-fg-muted')} />
          <span className="min-w-0 flex-1 truncate">
            <span className="font-medium">{label}</span>
            {subject && <span className="text-fg-muted"> “{subject}”</span>}
          </span>
          {!result ? (
            <Loader2 aria-label={t('common.loading')} className="size-3.5 shrink-0 motion-safe:animate-spin text-fg-subtle" />
          ) : result.is_error ? (
            <Badge tone="danger">{t('live.toolFailed')}</Badge>
          ) : null}
        </summary>
        <div className="grid gap-2 border-t px-3 py-2 text-xs">
          <pre className="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-fg-muted scrollbar-thin">{formatInput(input)}</pre>
          {result && <pre className="max-h-72 overflow-auto whitespace-pre-wrap break-words font-mono scrollbar-thin">{output || t('live.emptyResult')}</pre>}
        </div>
      </details>
    </li>
  )
}

/** Arguments as `name: value` lines, not JSON. */
function formatInput(input: Record<string, unknown>) {
  return Object.entries(input)
    .map(([key, value]) => `${key}: ${typeof value === 'string' ? value : JSON.stringify(value)}`)
    .join('\n')
}

function resultText(output: unknown): string {
  if (typeof output === 'string') return output
  if (Array.isArray(output)) return output.map((part) => (part && typeof part === 'object' && 'text' in part ? String(part.text) : JSON.stringify(part))).join('\n')
  return output === null || output === undefined ? '' : JSON.stringify(output, null, 2)
}

function FollowUp({ id, disabled }: { id: string; disabled: boolean }) {
  const { t } = useTranslation()
  const [text, setText] = useState('')
  const { send } = useLiveActions()
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!text.trim() || disabled) return
    send.mutate({ id, text: text.trim() }, { onSuccess: () => setText('') })
  }
  return (
    <form onSubmit={submit} className="grid gap-2">
      <label htmlFor="live-follow-up" className="sr-only">
        {t('live.followUp')}
      </label>
      <Textarea
        id="live-follow-up"
        rows={2}
        value={text}
        placeholder={t('live.followUp')}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) e.currentTarget.form?.requestSubmit()
        }}
      />
      {send.isError && <ErrorState compact message={errorMessage(send.error, t)} />}
      <div className="flex justify-end">
        <Button type="submit" size="sm" disabled={disabled || !text.trim() || send.isPending}>
          <Send />
          {t('live.send')}
        </Button>
      </div>
    </form>
  )
}
