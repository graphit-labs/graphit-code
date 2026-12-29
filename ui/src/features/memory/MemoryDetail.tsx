import { useState, type ReactNode } from 'react'
import { Link, useNavigate } from 'react-router'
import { useTranslation } from 'react-i18next'
import { History, Pencil, SearchX, Trash2 } from 'lucide-react'
import { ApiError } from '@/api/client'
import { useFeature, useMemory, useMemoryHistory, useMemoryWrite, type MemoryScope } from '@/api/queries'
import type { Memory, MemoryRevision } from '@/api/schemas'
import { Actor } from '@/components/domain'
import { Markdown } from '@/components/markdown'
import { SectionTitle } from '@/components/page'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { MemoryBadges } from './MemoryBadges'
import { MemoryEditor } from './MemoryEditor'

/** One memory: its text, who wrote it, how it changed, and the edit and delete actions. */
export function MemoryDetail({ scope, id }: { scope: MemoryScope; id: string }) {
  const { t } = useTranslation()
  const memory = useMemory(scope, id)
  const writable = useFeature('memory_write')
  const [editing, setEditing] = useState(false)
  const [deleting, setDeleting] = useState(false)

  if (memory.isPending) {
    return (
      <ProjectGate when={scope === 'project'}>
        <SkeletonList rows={6} label={t('common.loading')} />
      </ProjectGate>
    )
  }
  if (memory.isError && !(memory.error instanceof ApiError && memory.error.status === 404)) {
    return <ErrorState message={errorMessage(memory.error, t)} onRetry={() => void memory.refetch()} retrying={memory.isFetching} />
  }
  if (!memory.data) {
    return (
      <EmptyState icon={<SearchX />} title={t('memory.gone.title')}>
        {t('memory.gone.body')}
      </EmptyState>
    )
  }
  const item = memory.data
  return (
    <article className="grid grid-cols-[minmax(0,1fr)] gap-6">
      <header className="grid gap-2">
        <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
          <h1 className="min-w-0 flex-1 basis-64 break-words text-xl font-semibold tracking-tight">{item.title}</h1>
          {writable && (
            <div className="flex gap-2">
              <Button variant="secondary" size="sm" onClick={() => setEditing(true)}>
                <Pencil />
                {t('common.edit')}
              </Button>
              <Button variant="ghost" size="sm" className="text-danger hover:bg-danger-soft" onClick={() => setDeleting(true)}>
                <Trash2 />
                {t('common.delete')}
              </Button>
            </div>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <MemoryBadges memory={item} />
        </div>
        <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-fg-muted">
          {t('memory.updatedBy')} <Actor id={item.updated_by} /> <span aria-hidden>·</span> <RelativeTime value={item.updated_at} />
        </p>
      </header>

      <Card className="p-5">
        <Markdown>{item.body}</Markdown>
      </Card>

      {item.tags.length > 0 && (
        <section aria-labelledby="memory-tags">
          <SectionTitle id="memory-tags">{t('memory.tags')}</SectionTitle>
          <div className="flex flex-wrap gap-2">
            {item.tags.map((tag) => (
              <Link key={tag} to={`/memory?${new URLSearchParams({ ...(scope === 'user' ? { scope } : {}), tag })}`} className="rounded-md border bg-surface px-2 py-1 text-sm hover:border-border-strong">
                #{tag}
              </Link>
            ))}
          </div>
        </section>
      )}

      <Revisions scope={scope} id={id} />

      {editing && <MemoryEditor scope={scope} memory={item} open onOpenChange={setEditing} />}
      <DeleteMemory scope={scope} memory={item} open={deleting} onOpenChange={setDeleting} />
    </article>
  )
}

function DeleteMemory({ scope, memory, open, onOpenChange }: { scope: MemoryScope; memory: Memory; open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation()
  const { remove } = useMemoryWrite(scope)
  const toast = useToast()
  const navigate = useNavigate()
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('memory.delete.title')}
      impact={
        <>
          <p className="font-medium text-fg">{memory.title}</p>
          <p className="mt-1">{t(memory.attributes.mandatory ? 'memory.delete.impactMandatory' : `memory.delete.impact.${scope}`)}</p>
        </>
      }
      confirmLabel={t('common.delete')}
      pending={remove.isPending}
      onConfirm={() =>
        remove.mutate(memory.id, {
          onSuccess: () => {
            onOpenChange(false)
            toast({ tone: 'success', title: t('memory.delete.done'), description: memory.title })
            navigate(`/memory${scope === 'user' ? '?scope=user' : ''}`)
          },
          onError: (error) => toast({ tone: 'danger', title: t('memory.delete.failed'), description: errorMessage(error, t) }),
        })
      }
    />
  )
}

/** How the memory changed, newest first: who changed what, with the old and new text. */
function Revisions({ scope, id }: { scope: MemoryScope; id: string }) {
  const { t } = useTranslation()
  const history = useMemoryHistory(scope, id)
  const revisions = history.data?.revisions ?? []
  return (
    <section aria-labelledby="memory-history">
      <SectionTitle id="memory-history" count={history.data ? revisions.length : undefined}>
        {t('memory.history.title')}
      </SectionTitle>
      {history.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} />
      ) : history.isError ? (
        <ErrorState compact message={errorMessage(history.error, t)} onRetry={() => void history.refetch()} retrying={history.isFetching} />
      ) : revisions.length === 0 ? (
        <p className="flex items-center gap-2 text-sm text-fg-muted">
          <History aria-hidden className="size-4" />
          {history.data?.creation ? (
            <span className="flex flex-wrap items-center gap-1">
              {t('memory.history.unchanged')} <Actor id={history.data.creation.actor} />
            </span>
          ) : (
            t('memory.history.none')
          )}
        </p>
      ) : (
        <ol className="grid gap-3">
          {[...revisions].reverse().map((revision, index) => (
            <li key={revision.after?.revision ?? `deleted-${index}`}>
              <Change revision={revision} />
            </li>
          ))}
        </ol>
      )}
    </section>
  )
}

function Change({ revision }: { revision: MemoryRevision }) {
  const { t } = useTranslation()
  const { before, after } = revision
  const markers = (m?: Memory | null) =>
    [m?.attributes.mandatory && t('memory.marker.mandatory'), m?.attributes.important && t('memory.marker.important'), m?.attributes.classification && t(`memory.class.${m.attributes.classification}`)]
      .filter(Boolean)
      .join(', ') || '—'
  const added = after?.tags.filter((tag) => !before?.tags.includes(tag)) ?? []
  const removed = before?.tags.filter((tag) => !after?.tags.includes(tag)) ?? []
  return (
    <Card className="grid gap-2 p-4 text-sm">
      <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-fg-muted">
        <Actor id={revision.actor} /> <span aria-hidden>·</span>
        {after ? <RelativeTime value={after.updated_at} /> : t('memory.history.deleted')}
      </p>
      {before && after && before.title !== after.title && (
        <Field label={t('memory.editor.title')}>
          <del className="text-fg-muted">{before.title}</del> <span aria-hidden>→</span> <ins className="no-underline">{after.title}</ins>
        </Field>
      )}
      {before && after && before.body !== after.body && (
        <Field label={t('memory.editor.body')}>
          <div className="grid gap-2 sm:grid-cols-2">
            <p className="whitespace-pre-wrap break-words rounded-md bg-danger-soft/50 p-2">
              <span className="sr-only">{t('memory.history.before')}: </span>
              {before.body}
            </p>
            <p className="whitespace-pre-wrap break-words rounded-md bg-success-soft/50 p-2">
              <span className="sr-only">{t('memory.history.after')}: </span>
              {after.body}
            </p>
          </div>
        </Field>
      )}
      {(added.length > 0 || removed.length > 0) && (
        <Field label={t('memory.tags')}>
          {added.map((tag) => `+#${tag}`).concat(removed.map((tag) => `−#${tag}`)).join('  ')}
        </Field>
      )}
      {before && after && markers(before) !== markers(after) && (
        <Field label={t('memory.markers')}>
          <del className="text-fg-muted">{markers(before)}</del> <span aria-hidden>→</span> {markers(after)}
        </Field>
      )}
    </Card>
  )
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid gap-0.5">
      <span className="text-xs font-medium uppercase tracking-wide text-fg-subtle">{label}</span>
      <div className="break-words">{children}</div>
    </div>
  )
}
