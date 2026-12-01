import { useDeferredValue, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowLeft, FileText, Search, SearchX } from 'lucide-react'
import { useContextCodeSearch, useContextDocHeads, useContextDocPage, useContextDocSearch, useContextSource, type ContextRef } from '@/api/hub'
import type { Entity } from '@/api/schemas'
import { Markdown } from '@/components/markdown'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { CodeView } from '@/features/code/CodeView'
import { SymbolIcon } from '@/features/code/SymbolIcon'
import { domainOf, resolveDocLink } from '@/features/docs/paths'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'

/**
 * Reads a shared code index or docs set in place: search it, open a symbol's source or a page.
 * With `published` the reads go straight to the provider, so nothing has to be installed.
 */
export function ContextReader({ context }: { context: ContextRef }) {
  return context.kind === 'ast' ? <CodeReader context={context} /> : <DocsReader context={context} />
}

function SearchBox({ value, onChange, label }: { value: string; onChange: (value: string) => void; label: string }) {
  return (
    <div className="relative">
      <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
      <Input type="search" value={value} onChange={(e) => onChange(e.target.value)} placeholder={label} aria-label={label} className="pl-8" />
    </div>
  )
}

function CodeReader({ context }: { context: ContextRef }) {
  const { t } = useTranslation()
  const [text, setText] = useState('')
  const query = useDeferredValue(text.trim())
  const search = useContextCodeSearch(context, query)
  const [open, setOpen] = useState<Entity | undefined>()
  const results = search.data?.results ?? []

  if (open) return <SourcePane context={context} entity={open} onBack={() => setOpen(undefined)} />
  return (
    <div className="grid gap-3">
      <SearchBox value={text} onChange={setText} label={t('hub.read.searchCode')} />
      {!query ? (
        <p className="text-sm text-fg-muted">{t('hub.read.codeHint')}</p>
      ) : search.isPending ? (
        <SkeletonList rows={4} label={t('common.loading')} />
      ) : search.isError ? (
        <ErrorState compact message={errorMessage(search.error, t)} onRetry={() => void search.refetch()} retrying={search.isFetching} />
      ) : search.data?.status === 'index_absent' || search.data?.status === 'index_empty' ? (
        <EmptyState compact icon={<SearchX />} title={t('hub.read.noIndex')} />
      ) : results.length === 0 ? (
        <EmptyState compact icon={<SearchX />} title={t('hub.read.noResults', { query })} />
      ) : (
        <ul className="divide-y rounded-lg border" aria-label={t('hub.read.codeResults')} aria-busy={search.isFetching}>
          {results.map((entity) => (
            <li key={entity.entity_key}>
              <button
                type="button"
                onClick={() => setOpen(entity)}
                className="flex w-full min-w-0 items-start gap-2 px-3 py-2 text-left hover:bg-surface-2 pointer-coarse:py-3"
              >
                <SymbolIcon kind={entity.kind} className="mt-0.5 size-4 shrink-0 text-fg-subtle" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-medium">{entity.name}</span>
                  <span className="block truncate font-mono text-xs text-fg-muted">
                    {entity.path}
                    {entity.start_line ? `:${entity.start_line}` : ''}
                  </span>
                </span>
                <span className="shrink-0 text-xs text-fg-subtle">{entity.kind}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function SourcePane({ context, entity, onBack }: { context: ContextRef; entity: Entity; onBack: () => void }) {
  const { t } = useTranslation()
  const source = useContextSource(context, entity)
  const heading = useRef<HTMLHeadingElement>(null)
  useEffect(() => heading.current?.focus(), [])
  const lines = entity.start_line && entity.end_line ? { start: entity.start_line, end: entity.end_line } : undefined
  return (
    <section className="grid min-w-0 gap-3" aria-labelledby="hub-source-title">
      <Button variant="ghost" size="sm" className="justify-self-start" onClick={onBack}>
        <ArrowLeft />
        {t('hub.read.backToResults')}
      </Button>
      <div className="min-w-0">
        <h3 id="hub-source-title" ref={heading} tabIndex={-1} className="flex items-center gap-2 font-semibold outline-none">
          <SymbolIcon kind={entity.kind} className="size-4 shrink-0 text-fg-subtle" />
          <span className="truncate">{entity.name}</span>
        </h3>
        <p className="truncate font-mono text-xs text-fg-muted">{entity.path}</p>
      </div>
      {source.isPending ? (
        <SkeletonList rows={6} label={t('common.loading')} />
      ) : source.isError ? (
        <ErrorState compact message={errorMessage(source.error, t)} onRetry={() => void source.refetch()} retrying={source.isFetching} />
      ) : (
        <CodeView
          code={source.data.selection.source}
          path={entity.path}
          firstLine={source.data.selection.start_line ?? 1}
          highlight={lines}
          label={entity.path}
          className="max-h-[32rem]"
        />
      )}
    </section>
  )
}

function DocsReader({ context }: { context: ContextRef }) {
  const { t } = useTranslation()
  const [text, setText] = useState('')
  const query = useDeferredValue(text.trim())
  const heads = useContextDocHeads(context)
  const search = useContextDocSearch(context, query)
  const [slug, setSlug] = useState<string | undefined>()

  if (slug) return <PagePane context={context} slug={slug} onOpen={setSlug} onBack={() => setSlug(undefined)} />
  return (
    <div className="grid gap-3">
      <SearchBox value={text} onChange={setText} label={t('hub.read.searchDocs')} />
      {query ? (
        search.isPending ? (
          <SkeletonList rows={4} label={t('common.loading')} />
        ) : search.isError ? (
          <ErrorState compact message={errorMessage(search.error, t)} onRetry={() => void search.refetch()} retrying={search.isFetching} />
        ) : search.data.length === 0 ? (
          <EmptyState compact icon={<SearchX />} title={t('hub.read.noResults', { query })} />
        ) : (
          <ul className="divide-y rounded-lg border" aria-label={t('hub.read.docResults')} aria-busy={search.isFetching}>
            {search.data.map((hit) => (
              <li key={hit.slug}>
                <button type="button" onClick={() => setSlug(hit.slug)} className="block w-full px-3 py-2 text-left hover:bg-surface-2 pointer-coarse:py-3">
                  <span className="block font-medium">{hit.title}</span>
                  {hit.preview && <span className="mt-0.5 line-clamp-2 text-sm text-fg-muted">{hit.preview.text}</span>}
                </button>
              </li>
            ))}
          </ul>
        )
      ) : heads.isPending ? (
        <SkeletonList rows={5} label={t('common.loading')} />
      ) : heads.isError ? (
        <ErrorState compact message={errorMessage(heads.error, t)} onRetry={() => void heads.refetch()} retrying={heads.isFetching} />
      ) : heads.data.heads.length === 0 ? (
        <EmptyState compact icon={<FileText />} title={t('hub.read.noPages')} />
      ) : (
        <ul className="max-h-[24rem] divide-y overflow-y-auto rounded-lg border scrollbar-thin" aria-label={t('hub.read.pages')}>
          {heads.data.heads.map((head) => (
            <li key={head.slug}>
              <button type="button" onClick={() => setSlug(head.slug)} className="flex w-full min-w-0 items-center gap-2 px-3 py-2 text-left hover:bg-surface-2 pointer-coarse:py-3">
                <FileText aria-hidden className="size-3.5 shrink-0 text-fg-subtle" />
                <span className="min-w-0 flex-1 truncate">{head.title}</span>
                {domainOf(head.source_path) && <span className="shrink-0 text-xs text-fg-subtle">{domainOf(head.source_path)}</span>}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function PagePane({ context, slug, onOpen, onBack }: { context: ContextRef; slug: string; onOpen: (slug: string) => void; onBack: () => void }) {
  const { t } = useTranslation()
  const page = useContextDocPage(context, slug)
  const heads = useContextDocHeads(context)
  const heading = useRef<HTMLHeadingElement>(null)
  useEffect(() => heading.current?.focus(), [slug])
  const document = page.data?.state === 'found' ? page.data.document : undefined
  // Links between pages of this docs set open here; resolveDocLink answers with a Docs route.
  const resolve = (href: string) => {
    const route = document ? resolveDocLink(href, document.source_path, heads.data?.heads ?? []) : null
    const target = route?.match(/^\/docs\/([^#]+)/)?.[1]
    return target ? `#hub-page-${target}` : null
  }
  return (
    <section
      className="grid min-w-0 gap-3"
      aria-labelledby="hub-page-title"
      onClickCapture={(event) => {
        const anchor = (event.target as HTMLElement).closest('a')
        const target = anchor?.getAttribute('href')?.match(/#hub-page-(.+)$/)?.[1]
        if (target) {
          event.preventDefault()
          onOpen(decodeURIComponent(target))
        }
      }}
    >
      <Button variant="ghost" size="sm" className="justify-self-start" onClick={onBack}>
        <ArrowLeft />
        {t('hub.read.backToPages')}
      </Button>
      {page.isPending ? (
        <SkeletonList rows={8} label={t('common.loading')} />
      ) : page.isError ? (
        <ErrorState compact message={errorMessage(page.error, t)} onRetry={() => void page.refetch()} retrying={page.isFetching} />
      ) : !document ? (
        <EmptyState compact icon={<SearchX />} title={t('hub.read.pageGone')} />
      ) : (
        <article className="grid min-w-0 gap-3">
          <header className="border-b pb-2">
            {/* Pages usually open with their own title; then the heading only names the region. */}
            <h3 id="hub-page-title" ref={heading} tabIndex={-1} className={cn('text-md font-semibold outline-none', document.body.trimStart().startsWith('# ') && 'sr-only')}>
              {document.title}
            </h3>
            {document.source_path && <p className="truncate font-mono text-xs text-fg-muted">{document.source_path}</p>}
          </header>
          <Markdown resolveLink={resolve}>{document.body}</Markdown>
        </article>
      )}
    </section>
  )
}
