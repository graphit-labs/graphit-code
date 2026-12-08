import { useDeferredValue, useEffect, useMemo } from 'react'
import { Link, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, PackageSearch, Search, SearchX } from 'lucide-react'
import { isContext, listingKey, matches, useCatalogue, useHubProvider, type Listing } from '@/api/hub'
import { InlineMarkdown } from '@/components/markdown'
import { BackLink } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { useIsDesktop } from '@/lib/use-media'
import { cn } from '@/lib/utils'
import { ArtifactDetail } from './ArtifactDetail'
import { AskLive, KindIcon } from './kinds'
import { scrollMainToTop, useInstalled } from './lib'

const ALL = 'all'

/**
 * Find: one search over everything shared on the Broker, across publishers. Picking a result
 * opens it next to the list (its own view on narrow screens), where it can be read in place or
 * installed.
 */
export function Catalogue() {
  const { t } = useTranslation()
  const desktop = useIsDesktop()
  const [params, setParams] = useSearchParams()
  const text = params.get('q') ?? ''
  const kind = params.get('kind') ?? ALL
  const publisher = params.get('publisher') ?? ALL
  const selected = params.get('item') ?? undefined
  const query = useDeferredValue(text)
  const catalogue = useCatalogue()
  const installed = useInstalled()

  const update = (changes: Record<string, string | undefined>) =>
    setParams(
      (current) => {
        const next = new URLSearchParams(current)
        for (const [key, value] of Object.entries(changes)) {
          if (value === undefined || value === '' || value === ALL) next.delete(key)
          else next.set(key, value)
        }
        return next
      },
      { replace: true },
    )

  const kinds = useMemo(() => [...new Set(catalogue.listings.map((l) => l.artifact_type))].sort(), [catalogue.listings])
  const results = useMemo(
    () =>
      catalogue.listings
        .filter((l) => (kind === ALL || l.artifact_type === kind) && (publisher === ALL || l.producer === publisher) && matches(l, query))
        .sort((a, b) => a.name.localeCompare(b.name)),
    [catalogue.listings, kind, publisher, query],
  )
  const chosen = selected ? catalogue.listings.find((l) => listingKey(l) === selected) : undefined
  // On narrow screens the detail and the list are separate views: each opens at its top.
  useEffect(() => {
    if (!desktop) scrollMainToTop()
  }, [desktop, selected])
  const back = `/hub/catalog${(() => {
    const rest = new URLSearchParams(params)
    rest.delete('item')
    const value = rest.toString()
    return value ? `?${value}` : ''
  })()}`

  const detail = selected ? (
    catalogue.pending && !chosen ? (
      <SkeletonList rows={6} label={t('common.loading')} />
    ) : chosen ? (
      <ArtifactDetail key={selected} listing={chosen} installed={installed} />
    ) : (
      <EmptyState icon={<SearchX />} title={t('hub.find.gone.title')}>
        {t('hub.find.gone.body')}
      </EmptyState>
    )
  ) : null

  if (!desktop && selected) {
    return (
      <div className="grid gap-3">
        <BackLink to={back}>{t('hub.find.back')}</BackLink>
        {detail}
      </div>
    )
  }

  const filtered = text.trim() !== '' || kind !== ALL || publisher !== ALL
  return (
    <div className="grid gap-4 lg:grid-cols-[minmax(0,24rem)_minmax(0,1fr)] lg:items-start">
      <section aria-labelledby="hub-find-title" className="grid min-w-0 gap-3">
        <h2 id="hub-find-title" className="sr-only">
          {t('hub.find.title')}
        </h2>
        <div className="relative">
          <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
          <Input
            type="search"
            value={text}
            onChange={(e) => update({ q: e.target.value })}
            placeholder={t('hub.find.search')}
            aria-label={t('hub.find.search')}
            className="pl-8"
          />
        </div>
        <div className="flex flex-wrap gap-2">
          <Select value={kind} onValueChange={(value) => update({ kind: value })}>
            <SelectTrigger className="h-8 min-w-36 flex-1 pointer-coarse:h-11" aria-label={t('hub.find.kind')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>{t('hub.find.allKinds')}</SelectItem>
              {kinds.map((k) => (
                <SelectItem key={k} value={k}>
                  {t(`hub.kind.${k}`, { defaultValue: k })}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Select value={publisher} onValueChange={(value) => update({ publisher: value })}>
            <SelectTrigger className="h-8 min-w-36 flex-1 pointer-coarse:h-11" aria-label={t('hub.find.publisher')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={ALL}>{t('hub.find.allPublishers')}</SelectItem>
              {(catalogue.publishers.data?.projects ?? []).map((p) => (
                <SelectItem key={p.id} value={p.id}>
                  {p.name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        {catalogue.publishers.isError ? (
          <ErrorState message={errorMessage(catalogue.publishers.error, t)} onRetry={() => void catalogue.refetch()} retrying={catalogue.fetching} />
        ) : catalogue.pending && catalogue.listings.length === 0 ? (
          <SkeletonList rows={6} label={t('common.loading')} />
        ) : (
          <>
            {catalogue.failed.length > 0 && (
              <ErrorState
                compact
                title={t('hub.find.partial', { count: catalogue.failed.length, names: catalogue.failed.map((f) => f.name).join(', ') })}
                message={errorMessage(catalogue.failed[0]!.error, t)}
                onRetry={() => void catalogue.refetch()}
                retrying={catalogue.fetching}
              />
            )}
            {results.length === 0 ? (
              <Card>
                {filtered ? (
                  <EmptyState
                    compact
                    icon={<SearchX />}
                    title={t('hub.find.noResults')}
                    action={
                      <Button size="sm" variant="secondary" onClick={() => update({ q: undefined, kind: undefined, publisher: undefined })}>
                        {t('hub.find.clear')}
                      </Button>
                    }
                  />
                ) : (
                  <EmptyState compact icon={<PackageSearch />} title={t('hub.find.empty.title')}>
                    {t('hub.find.empty.body')}
                  </EmptyState>
                )}
              </Card>
            ) : (
              <>
                <p className="text-sm text-fg-muted" aria-live="polite">
                  {t('hub.find.count', { count: results.length })}
                </p>
                <ul className="grid gap-1.5" aria-label={t('hub.find.results')} aria-busy={catalogue.fetching}>
                  {results.map((listing) => (
                    <li key={listingKey(listing)}>
                      <ResultRow listing={listing} selected={selected === listingKey(listing)} installed={installed.has(listing)} params={params} />
                    </li>
                  ))}
                </ul>
              </>
            )}
          </>
        )}
      </section>
      {desktop && (
        <section aria-label={t('hub.find.detail')} className="min-w-0 lg:sticky lg:top-4">
          {detail ?? (
            <Card>
              <EmptyState icon={<PackageSearch />} title={t('hub.find.pick.title')}>
                {t('hub.find.pick.body')}
              </EmptyState>
            </Card>
          )}
        </section>
      )}
    </div>
  )
}

function ResultRow({ listing, selected, installed, params }: { listing: Listing; selected: boolean; installed: boolean; params: URLSearchParams }) {
  const { t } = useTranslation()
  const provider = useHubProvider()
  const next = new URLSearchParams(params)
  next.set('item', listingKey(listing))
  // Code indexes and docs can go straight to Live search, read where they are published.
  const askable = isContext(listing.artifact_type) ? listing.latest : undefined
  return (
    <div
      className={cn(
        'flex min-w-0 items-start rounded-lg border bg-surface hover:border-border-strong',
        selected && 'border-accent bg-accent-soft/50 hover:border-accent',
      )}
    >
      <Link to={`/hub/catalog?${next.toString()}`} aria-current={selected ? 'page' : undefined} className="flex min-w-0 flex-1 items-start gap-3 rounded-lg px-3 py-2.5">
        <span className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-md bg-surface-2 text-fg-muted">
          <KindIcon kind={listing.artifact_type} className="size-4" />
        </span>
        <span className="min-w-0 flex-1">
          <span className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
            <span className="truncate font-medium">{listing.name}</span>
            {installed && (
              <Badge tone="success">
                <CheckCircle2 />
                {isContext(listing.artifact_type) ? t('hub.find.onMachine') : t('hub.find.installed')}
              </Badge>
            )}
          </span>
          <span className="block truncate text-sm text-fg-muted">
            {t(`hub.kind.${listing.artifact_type}`, { defaultValue: listing.artifact_type })} · {listing.publisher}
            {listing.latest ? ` · ${listing.latest}` : ''}
          </span>
          {listing.description && <InlineMarkdown className="mt-0.5 line-clamp-2 text-sm text-fg-subtle">{listing.description}</InlineMarkdown>}
        </span>
      </Link>
      {askable && provider && (
        <span className="p-1.5">
          <AskLive name={listing.name} release={{ kind: listing.artifact_type, id: listing.id, version: askable, provider, producer: listing.producer }} />
        </span>
      )}
    </div>
  )
}
