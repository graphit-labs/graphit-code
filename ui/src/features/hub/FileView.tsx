import { useId, useState, type FormEvent } from 'react'
import type { UseQueryResult } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { FileQuestion } from 'lucide-react'
import { ApiError } from '@/api/client'
import { Markdown } from '@/components/markdown'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { CodeView } from '@/features/code/CodeView'
import { errorMessage } from '@/lib/errors'

/**
 * One file of an artifact, by its path inside the package. Markdown renders as a page (front
 * matter hidden); anything else shows as source.
 */
export function FileView({
  path,
  onPath,
  read,
  paths,
}: {
  path: string
  onPath: (path: string) => void
  read: UseQueryResult<{ content: { path: string; content: string } }>
  /** Known files of the package; without them the path is typed. */
  paths?: string[]
}) {
  const { t } = useTranslation()
  const id = useId()
  const [draft, setDraft] = useState(path)
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (draft.trim()) onPath(draft.trim())
  }
  const missing = read.error instanceof ApiError && read.error.status === 404
  return (
    <div className="grid min-w-0 gap-3">
      {paths && paths.length > 0 ? (
        <div className="flex flex-wrap gap-1.5" role="group" aria-label={t('hub.preview.files')}>
          {paths.map((p) => (
            <Button key={p} size="sm" variant={p === path ? 'soft' : 'ghost'} aria-pressed={p === path} onClick={() => onPath(p)} title={p} className="max-w-full font-mono">
              <span className="truncate">{p}</span>
            </Button>
          ))}
        </div>
      ) : (
        <form onSubmit={submit} className="flex flex-wrap items-end gap-2">
          <div className="grid min-w-0 flex-1 basis-48 gap-1.5">
            <Label htmlFor={id}>{t('hub.preview.path')}</Label>
            <Input id={id} value={draft} onChange={(e) => setDraft(e.target.value)} className="font-mono" spellCheck={false} />
          </div>
          <Button type="submit" variant="secondary" disabled={!draft.trim() || draft.trim() === path}>
            {t('hub.preview.open')}
          </Button>
        </form>
      )}
      {read.isPending && read.fetchStatus === 'idle' ? null : read.isPending ? (
        <SkeletonList rows={5} label={t('common.loading')} />
      ) : missing ? (
        <EmptyState compact icon={<FileQuestion />} title={t('hub.preview.missing', { path })}>
          {t('hub.preview.missingBody')}
        </EmptyState>
      ) : read.isError ? (
        <ErrorState compact message={errorMessage(read.error, t)} onRetry={() => void read.refetch()} retrying={read.isFetching} />
      ) : read.data ? (
        /\.(md|markdown)$/i.test(read.data.content.path) ? (
          <div className="max-h-[32rem] overflow-y-auto rounded-lg border p-4 scrollbar-thin">
            <Markdown>{read.data.content.content}</Markdown>
          </div>
        ) : (
          <CodeView code={read.data.content.content} path={read.data.content.path} label={read.data.content.path} className="max-h-[32rem]" />
        )
      ) : null}
    </div>
  )
}
