import { useState } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { Braces, Info, SearchX, TerminalSquare } from 'lucide-react'
import { post } from '@/api/client'
import { useAstSearch, useSelection, type SearchSettings } from '@/api/queries'
import { astSearch, type AstSearch, type Entity } from '@/api/schemas'
import { BackLink } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { useIsWide } from '@/lib/use-media'
import { cn } from '@/lib/utils'
import { symbolPath } from './paths'
import { QueryPanel } from './QueryPanel'
import { SearchBar } from './SearchBar'
import { loadSettings } from './settings'
import { SymbolIcon } from './SymbolIcon'
import { SymbolView } from './SymbolView'

/**
 * Code: search symbols, open one to read its source next to callers, callees and impact.
 * Results and symbol sit side by side on wide screens; elsewhere the symbol is its own view.
 */
export function CodePage() {
  const { t } = useTranslation()
  const { entityKey } = useParams()
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()
  const wide = useIsWide()
  const query = params.get('q') ?? ''
  const advancedQuery = params.get('view') === 'query'
  const [settings, setSettings] = useState<SearchSettings>(loadSettings)
  const search = useAstSearch(query, settings)
  const key = entityKey ? decodeURIComponent(entityKey) : undefined

  const onSearch = (next: string) => navigate(next ? `/code?q=${encodeURIComponent(next)}` : '/code')
  const toggleQuery = () => {
    const next = new URLSearchParams(params)
    if (advancedQuery) next.delete('view')
    else next.set('view', 'query')
    setParams(next)
  }

  const showList = !key || wide
  const backTo = query ? `/code?q=${encodeURIComponent(query)}` : '/code'

  return (
    <div className={cn('mx-auto w-full px-4 pb-10 pt-5 sm:px-6', key ? 'max-w-[100rem]' : 'max-w-4xl')}>
      {key && !wide ? (
        <h1 className="sr-only">{t('code.title')}</h1>
      ) : (
        <div className="mb-4 flex flex-wrap items-center gap-x-4 gap-y-2">
          <h1 className="text-xl font-semibold tracking-tight">{t('code.title')}</h1>
          <Button variant={advancedQuery ? 'soft' : 'ghost'} size="sm" className="ml-auto" aria-pressed={advancedQuery} onClick={toggleQuery}>
            <TerminalSquare />
            {t('code.advancedQuery')}
          </Button>
        </div>
      )}

      {advancedQuery ? (
        <QueryPanel />
      ) : (
        <>
          {showList && (
            <div className="mb-4">
              <SearchBar query={query} onSearch={onSearch} settings={settings} onSettings={setSettings} />
            </div>
          )}
          <div className={cn(key && wide && 'grid grid-cols-[20rem_minmax(0,1fr)] items-start gap-6 2xl:grid-cols-[22rem_minmax(0,1fr)]')}>
            {showList && (
              <div className={cn(key && wide && 'sticky top-0 max-h-[calc(100dvh-9rem)] overflow-y-auto rounded-lg border bg-surface scrollbar-thin')}>
                <Results query={query} search={search} selected={key} compact={!!key} onFallback={() => setSettings({ ...settings, mode: 'fts' })} />
              </div>
            )}
            {key && (
              <div className="min-w-0">
                {!wide && (
                  <BackLink to={backTo} className="mb-3">
                    {query ? t('code.backToResults') : t('code.backToSearch')}
                  </BackLink>
                )}
                <SymbolLoader entityKey={key} query={query} />
              </div>
            )}
          </div>
        </>
      )}
    </div>
  )
}

function Results({
  query,
  search,
  selected,
  compact,
  onFallback,
}: {
  query: string
  search: ReturnType<typeof useAstSearch>
  selected?: string
  compact: boolean
  onFallback: () => void
}) {
  const { t } = useTranslation()
  if (!query) {
    return compact ? null : (
      <EmptyState icon={<Braces />} title={t('code.idle.title')}>
        <p>{t('code.idle.body')}</p>
        <div className="mt-3 flex flex-wrap justify-center gap-2">
          {['search_entities', 'where are UI requests authorized', 'rerank'].map((example) => (
            <Link key={example} to={`/code?q=${encodeURIComponent(example)}`} className="rounded-md border bg-surface px-2 py-1 font-mono text-xs text-fg hover:border-border-strong">
              {example}
            </Link>
          ))}
        </div>
      </EmptyState>
    )
  }
  if (search.isPending) return <SkeletonList rows={6} label={t('common.loading')} className="p-4" />
  if (search.isError) return <ErrorState className="m-2" message={errorMessage(search.error, t)} onRetry={() => void search.refetch()} retrying={search.isFetching} />

  const data = search.data
  if (data.status !== 'available') return <Unavailable status={data.status} onFallback={onFallback} />
  if (data.results.length === 0) {
    return (
      <EmptyState compact icon={<SearchX />} title={t('code.noResults.title', { query })}>
        {t('code.noResults.body')}
      </EmptyState>
    )
  }

  return (
    <div aria-busy={search.isFetching}>
      {data.vector_status && (
        <p className="m-2 flex items-start gap-2 rounded-md bg-info-soft px-3 py-2 text-sm text-fg">
          <Info aria-hidden className="mt-0.5 size-4 shrink-0 text-info" />
          <span>
            {t('code.textOnly')}{' '}
            <Link to="/status" className="font-medium text-accent underline-offset-2 hover:underline">
              {t('code.textOnlyLink')}
            </Link>
          </span>
        </p>
      )}
      <p className="sr-only" aria-live="polite">
        {t('code.resultCount', { count: data.results.length })}
      </p>
      <ul className={cn(!compact && 'divide-y rounded-lg border bg-surface')} aria-label={t('code.resultsLabel')}>
        {data.results.map((entity) => (
          <li key={entity.entity_key}>
            <Link
              to={symbolPath(entity.entity_key, query)}
              aria-current={selected === entity.entity_key ? 'page' : undefined}
              className="flex items-start gap-3 px-4 py-2.5 hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60"
            >
              <SymbolIcon kind={entity.kind} className="mt-0.5 size-4 shrink-0 text-fg-muted" />
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-2">
                  <span className="truncate font-mono font-medium">{entity.name}</span>
                  {!compact && <Badge tone="outline">{t(`code.kinds.${entity.kind}`, { defaultValue: entity.kind })}</Badge>}
                </span>
                <span className="block truncate font-mono text-xs text-fg-muted" title={entity.path}>
                  {entity.path}
                  {entity.start_line ? `:${entity.start_line}` : ''}
                </span>
              </span>
            </Link>
          </li>
        ))}
      </ul>
    </div>
  )
}

function Unavailable({ status, onFallback }: { status: AstSearch['status']; onFallback: () => void }) {
  const { t } = useTranslation()
  const model = status === 'model_disabled' || status === 'model_unavailable'
  return (
    <EmptyState
      compact
      icon={<SearchX />}
      title={t(`code.unavailable.${status}.title`)}
      action={
        model ? (
          <Button size="sm" onClick={onFallback}>
            {t('code.unavailable.useText')}
          </Button>
        ) : (
          <Button asChild size="sm">
            <Link to="/status">{t('code.unavailable.openStatus')}</Link>
          </Button>
        )
      }
    >
      {t(`code.unavailable.${status}.body`)}
    </EmptyState>
  )
}

/**
 * Resolves a deep-linked symbol key to its entity. The daemon has no "get entity" call, so this
 * runs a text search for the symbol's name and picks the exact key.
 */
function SymbolLoader({ entityKey, query }: { entityKey: string; query: string }) {
  const { t } = useTranslation()
  const selection = useSelection()
  const name = entityKey.split('#').pop() ?? entityKey
  const lookup = useQuery({
    queryKey: ['ast', 'entity', selection, entityKey],
    queryFn: ({ signal }) => post('/api/ast/search', { selection, search: { query: name, mode: 'fts', k: 50, rerank: false } }, astSearch, signal),
    enabled: !!selection,
    select: (data): Entity | null => data.results.find((e) => e.entity_key === entityKey) ?? null,
  })
  if (lookup.isPending) return <SkeletonList rows={8} label={t('common.loading')} />
  if (lookup.isError) return <ErrorState message={errorMessage(lookup.error, t)} onRetry={() => void lookup.refetch()} retrying={lookup.isFetching} />
  if (!lookup.data) {
    return (
      <EmptyState icon={<SearchX />} title={t('code.gone.title')}>
        {t('code.gone.body')}
      </EmptyState>
    )
  }
  return <SymbolView entity={lookup.data} query={query} />
}
