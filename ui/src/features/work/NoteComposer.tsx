import { useId, useState, type FormEvent, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Send } from 'lucide-react'
import { useAddNote, useFeature } from '@/api/queries'
import type { CommentKind } from '@/api/schemas'
import { Button } from '@/components/ui/button'
import { Input, Textarea } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Kbd, modKey } from '@/components/ui/kbd'
import { errorMessage } from '@/lib/errors'

const KINDS: CommentKind[] = ['note', 'decision', 'problem', 'lesson']

/**
 * Leave a note for the agent on a task, or post a progress update on a session
 * (the task store accepts only progress notes on sessions).
 */
export function NoteComposer(props: { id: string; target: 'task' | 'session' }) {
  return useFeature('task_write') ? <Composer {...props} /> : null
}

function Composer({ id, target }: { id: string; target: 'task' | 'session' }) {
  const { t } = useTranslation()
  const add = useAddNote()
  const uid = useId()
  const [kind, setKind] = useState<CommentKind>('note')
  const [body, setBody] = useState('')
  const [nextStep, setNextStep] = useState('')
  const [sent, setSent] = useState(false)

  const submit = (event?: FormEvent) => {
    event?.preventDefault()
    if (!body.trim()) return
    add.mutate(
      target === 'session'
        ? { id, body: body.trim(), kind: 'progress', ...(nextStep.trim() ? { next_step: nextStep.trim() } : {}) }
        : { id, body: body.trim(), kind },
      {
        onSuccess: () => {
          setBody('')
          setNextStep('')
          setSent(true)
        },
      },
    )
  }

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) submit()
  }

  return (
    <form onSubmit={submit} className="grid gap-3 rounded-lg border bg-surface p-3" aria-labelledby={`${uid}-title`}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 id={`${uid}-title`} className="font-semibold">
          {target === 'session' ? t('note.progressTitle') : t('note.title')}
        </h3>
        {target === 'task' && (
          <Segmented aria-label={t('note.kind')} value={kind} onValueChange={(v) => setKind(v as CommentKind)}>
            {KINDS.map((value) => (
              <SegmentedItem key={value} value={value}>
                {t(`note.kinds.${value}`)}
              </SegmentedItem>
            ))}
          </Segmented>
        )}
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={`${uid}-body`} className="sr-only">
          {target === 'session' ? t('note.progressLabel') : t('note.label')}
        </Label>
        <Textarea
          id={`${uid}-body`}
          value={body}
          onChange={(e) => {
            setBody(e.target.value)
            setSent(false)
          }}
          onKeyDown={onKeyDown}
          placeholder={target === 'session' ? t('note.progressPlaceholder') : t(`note.placeholders.${kind}`)}
          aria-invalid={add.isError || undefined}
          aria-describedby={add.isError ? `${uid}-error` : undefined}
          rows={3}
        />
      </div>
      {target === 'session' && (
        <div className="grid gap-1.5">
          <Label htmlFor={`${uid}-next`}>{t('note.nextStep')}</Label>
          <Input id={`${uid}-next`} value={nextStep} onChange={(e) => setNextStep(e.target.value)} onKeyDown={onKeyDown} placeholder={t('note.nextStepPlaceholder')} />
        </div>
      )}
      <div className="flex flex-wrap items-center gap-3">
        <p className="min-w-0 flex-1 text-sm" aria-live="polite">
          {add.isError ? (
            <span id={`${uid}-error`} className="text-danger">
              {errorMessage(add.error, t)}
            </span>
          ) : sent ? (
            <span className="inline-flex items-center gap-1.5 text-success">
              <CheckCircle2 aria-hidden className="size-4" />
              {target === 'session' ? t('note.progressSent') : t('note.sent')}
            </span>
          ) : (
            <span className="hidden text-fg-subtle sm:inline">
              {t('note.agentsSee')} <Kbd>{modKey}</Kbd>+<Kbd>↵</Kbd>
            </span>
          )}
        </p>
        <Button type="submit" variant="primary" disabled={!body.trim() || add.isPending}>
          <Send />
          {target === 'session' ? t('note.postProgress') : t('note.add')}
        </Button>
      </div>
    </form>
  )
}
