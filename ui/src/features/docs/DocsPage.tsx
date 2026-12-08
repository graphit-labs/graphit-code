import { useDeferredValue, useMemo, useState } from 'react'
import { Link, useParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { BookOpen, ChevronLeft, ChevronRight, FileText, MessageCircleQuestion, MousePointerClick, Search, SearchX } from 'lucide-react'
import { useDocHeads, useDocPage, useDocSearch, useFeature } from '@/api/queries'
import type { KnowledgeHead } from '@/api/schemas'
import { InlineMarkdown, Markdown } from '@/components/markdown'
import { BackLink } from '@/components/page'
import { Button } from '@/components/ui/button'
import { CopyButton } from '@/components/ui/copy-button'
import { Input } from '@/components/ui/input'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { useIsDesktop } from '@/lib/use-media'
import { cn } from '@/lib/utils'
import { DocHealth } from './DocHealth'
import { domainOf, resolveDocLink } from './paths'

/**
 * Docs: the project's documentation as a wiki. Pages are grouped by domain (their folder),
 * searchable, and read as rendered markdown with links between pages kept inside the app.
 */
export function DocsPage() {
  const { t } = useTranslation()
  const { slug } = useParams()
  const desktop = useIsDesktop()
  const page = slug ? decodeURIComponent(slug) : undefined

  if (!desktop && page) {
    return (
      <div className="mx-auto w-full max-w-3xl px-4 pb-10 pt-3">
        <BackLink to="/docs" className="mb-3">
          {t('docs.back')}
        </BackLink>
        <DocReader slug={page} />
      </div>
    )
  }
  return (
    <div className="flex h-full min-h-0">
      <DocIndex selected={page} className={cn(desktop ? 'w-[20rem] shrink-0 border-r xl:w-[22rem]' : 'flex-1')} />
      {desktop && (
        <div className="relative min-w-0 flex-1 overflow-y-auto scrollbar-thin">
          <div className="mx-auto w-full max-w-3xl px-6 pb-10 pt-5">
            {page ? (
              <DocReader slug={page} />
            ) : (
              <EmptyState icon={<MousePointerClick />} title={t('docs.pick.title')} className="mt-16">
                {t('docs.pick.body')}
              </EmptyState>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

function DocIndex({ selected, className }: { selected?: string; className?: string }) {
  const { t } = useTranslation()
  const heads = useDocHeads()
  // Questions about the docs go to Live search, which reads them with the rest of the project.
  const live = useFeature('live')
  const [text, setText] = useState('')
  const query = useDeferredValue(text.trim())
  const search = useDocSearch(query)
  const groups = useMemo(() => {
    const byDomain = new Map<string, KnowledgeHead[]>()
    for (const head of heads.data?.heads ?? []) {
      const domain = domainOf(head.source_path)
      byDomain.set(domain, [...(byDomain.get(domain) ?? []), head])
    }
    return [...byDomain].sort(([a], [b]) => (a === '' ? -1 : b === '' ? 1 : a.localeCompare(b)))
  }, [heads.data])

  return (
    <nav aria-labelledby="docs-title" className={cn('flex min-h-0 flex-col bg-surface', className)}>
      <div className="grid gap-3 border-b px-4 pb-3 pt-5">
        <h1 id="docs-title" className="text-xl font-semibold tracking-tight">
          {t('docs.title')}
        </h1>
        <div className="relative">
          <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
          <Input type="search" value={text} onChange={(e) => setText(e.target.value)} placeholder={t('docs.search')} aria-label={t('docs.search')} className="pl-8" />
        </div>
        <div className="flex flex-wrap gap-2">
          {live && (
            <Button asChild variant="secondary" size="sm" className="justify-start">
              <Link to="/live">
                <MessageCircleQuestion />
                {t('docs.openLive')}
              </Link>
            </Button>
          )}
          <DocHealth />
        </div>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto scrollbar-thin">
        {query ? (
          search.isPending ? (
            <SkeletonList rows={5} label={t('common.loading')} className="p-4" />
          ) : search.isError ? (
            <ErrorState className="m-4" message={errorMessage(search.error, t)} onRetry={() => void search.refetch()} retrying={search.isFetching} />
          ) : search.data.length === 0 ? (
            <EmptyState compact icon={<SearchX />} title={t('docs.noResults', { query })} />
          ) : (
            <ul className="divide-y" aria-label={t('docs.results')} aria-busy={search.isFetching}>
              {search.data.map((hit) => (
                <li key={hit.slug}>
                  <Link
                    to={`/docs/${encodeURIComponent(hit.slug)}`}
                    aria-current={selected === hit.slug ? 'page' : undefined}
                    className="block px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60"
                  >
                    <span className="block font-medium">{hit.title}</span>
                    {hit.preview && <InlineMarkdown className="mt-0.5 line-clamp-2 text-sm text-fg-muted">{hit.preview.text}</InlineMarkdown>}
                  </Link>
                </li>
              ))}
            </ul>
          )
        ) : heads.isPending ? (
          <SkeletonList rows={8} label={t('common.loading')} className="p-4" />
        ) : heads.isError ? (
          <ErrorState className="m-4" message={errorMessage(heads.error, t)} onRetry={() => void heads.refetch()} retrying={heads.isFetching} />
        ) : groups.length === 0 ? (
          <EmptyState compact icon={<BookOpen />} title={t('docs.empty.title')}>
            {t('docs.empty.body')}
          </EmptyState>
        ) : (
          <div className="grid gap-4 py-3">
            {groups.map(([domain, pages]) => (
              <section key={domain} aria-labelledby={`domain-${domain || 'root'}`}>
                <h2 id={`domain-${domain || 'root'}`} className="px-4 pb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">
                  {domain || t('docs.rootDomain')}
                </h2>
                <ul>
                  {pages.map((head) => (
                    <li key={head.slug}>
                      <Link
                        to={`/docs/${encodeURIComponent(head.slug)}`}
                        aria-current={selected === head.slug ? 'page' : undefined}
                        className="flex items-center gap-2 px-4 py-1.5 text-base hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60 aria-[current=page]:font-medium pointer-coarse:py-2.5"
                      >
                        <FileText aria-hidden className="size-3.5 shrink-0 text-fg-subtle" />
                        <span className="truncate">{head.title}</span>
                      </Link>
                    </li>
                  ))}
                </ul>
              </section>
            ))}
          </div>
        )}
      </div>
    </nav>
  )
}

function DocReader({ slug }: { slug: string }) {
  const { t } = useTranslation()
  const page = useDocPage(slug)
  const heads = useDocHeads()
  const head = heads.data?.heads.find((h) => h.slug === slug)
  if (page.isPending) return <SkeletonList rows={10} label={t('common.loading')} />
  if (page.isError) return <ErrorState message={errorMessage(page.error, t)} onRetry={() => void page.refetch()} retrying={page.isFetching} />
  const document = page.data?.state === 'found' ? page.data.document : undefined
  if (!document) {
    return (
      <EmptyState icon={<SearchX />} title={t('docs.gone.title')}>
        {t('docs.gone.body')}
      </EmptyState>
    )
  }
  const resolve = (href: string) => resolveDocLink(href, document.source_path, heads.data?.heads ?? [])
  return (
    <article className="grid grid-cols-[minmax(0,1fr)] gap-6">
      <header className="grid gap-1.5 border-b pb-4">
        <p className="flex min-w-0 items-center gap-1 font-mono text-sm text-fg-muted">
          <span className="truncate">{document.source_path ?? document.slug}</span>
          {document.source_path && <CopyButton value={document.source_path} label={t('docs.copyPath')} />}
        </p>
        {head?.updated_at && (
          <p className="text-sm text-fg-muted">
            {t('docs.updated')} <RelativeTime value={head.updated_at} />
          </p>
        )}
      </header>
      <Markdown resolveLink={resolve}>{document.body}</Markdown>
      {(document.previous || document.next) && (
        <nav aria-label={t('docs.pager')} className="grid grid-cols-2 gap-3 border-t pt-4">
          {document.previous ? (
            <Link to={`/docs/${encodeURIComponent(document.previous.slug)}`} className="flex min-w-0 items-center gap-1 rounded-lg border p-3 hover:border-border-strong">
              <ChevronLeft aria-hidden className="size-4 shrink-0" />
              <span className="truncate">{document.previous.title}</span>
            </Link>
          ) : (
            <span />
          )}
          {document.next && (
            <Link to={`/docs/${encodeURIComponent(document.next.slug)}`} className="flex min-w-0 items-center justify-end gap-1 rounded-lg border p-3 text-right hover:border-border-strong">
              <span className="truncate">{document.next.title}</span>
              <ChevronRight aria-hidden className="size-4 shrink-0" />
            </Link>
          )}
        </nav>
      )}
    </article>
  )
}
