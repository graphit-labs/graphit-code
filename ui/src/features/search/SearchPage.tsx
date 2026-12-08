import { useDeferredValue, useState, type ReactNode } from 'react'
import { Link, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Brain, Braces, FileText, ListChecks, MessageSquareText, Search, SearchX, Target, type LucideIcon } from 'lucide-react'
import { useFeature, useUnifiedSearch, type UnifiedSearchInput } from '@/api/queries'
import { SEARCH_KINDS, searchPeriod, type SearchBucket, type SearchHit, type SearchKind, type SearchLeg, type SearchPeriod } from '@/api/schemas'
import { InlineMarkdown } from '@/components/markdown'
import { Page, PageHeader, SectionTitle } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RelativeTime } from '@/components/ui/relative-time'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { hitPath } from './paths'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'

const KIND_ICON: Record<SearchKind, LucideIcon> = {
  task: Target,
  session: ListChecks,
  memory: Brain,
  answer: MessageSquareText,
  knowledge: FileText,
  ast: Braces,
}
const MODES = ['hybrid', 'fts', 'semantic'] as const
const SORTS = ['relevance', 'recent', 'timeline'] as const
const SCOPES = ['all', 'project', 'user'] as const
/** Quick periods: a span back from now, as the server reads them (`7d`, `4w`). */
const SPANS = ['any', '7d', '30d', '90d', '365d', 'custom'] as const

function pick<T extends string>(value: string | null, options: readonly T[], fallback: T): T {
  return options.includes(value as T) ? (value as T) : fallback
}

/**
 * Search everything Graphit keeps for this project and for you at once: tasks and sessions,
 * memories, Answers, docs and code. Filter by kind, owner and period; order by relevance or
 * date, or lay the matches out on a timeline.
 */
export function SearchPage() {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const [text, setText] = useState(params.get('q') ?? '')
  const deferred = useDeferredValue(text.trim())
  const semantic = useFeature('semantic_search')
  const kinds = (params.get('kinds') ?? '').split(',').filter((kind): kind is SearchKind => (SEARCH_KINDS as readonly string[]).includes(kind))
  const span = pick(params.get('span'), SPANS, 'any')
  const input: UnifiedSearchInput = {
    text: deferred,
    mode: pick(params.get('mode'), MODES, semantic ? 'hybrid' : 'fts'),
    kinds,
    scope: pick(params.get('scope'), SCOPES, 'all'),
    since: span === 'custom' ? (params.get('since') ?? undefined) : span === 'any' ? undefined : span,
    until: span === 'custom' ? (params.get('until') ?? undefined) : undefined,
    sort: pick(params.get('sort'), SORTS, 'relevance'),
    period: params.get('period') ? pick(params.get('period'), searchPeriod.options, 'day') : undefined,
  }
  const search = useUnifiedSearch(input)

  const set = (changes: Record<string, string | null>) => {
    const next = new URLSearchParams(params)
    for (const [key, value] of Object.entries(changes)) {
      if (value === null || value === '') next.delete(key)
      else next.set(key, value)
    }
    setParams(next, { replace: true })
  }
  const toggleKind = (kind: SearchKind) => {
    const next = kinds.includes(kind) ? kinds.filter((k) => k !== kind) : [...kinds, kind]
    set({ kinds: next.length ? next.join(',') : null })
  }

  return (
    <Page className="max-w-5xl">
      <PageHeader title={t('search.title')} description={t('search.about')} />
      <form
        role="search"
        className="relative"
        onSubmit={(event) => {
          event.preventDefault()
          set({ q: text.trim() || null })
        }}
      >
        <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
        <Input
          type="search"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onBlur={() => set({ q: text.trim() || null })}
          placeholder={t('search.placeholder')}
          aria-label={t('search.label')}
          className="h-10 pl-8 text-md"
        />
      </form>

      <div className="mt-3 grid gap-3">
        <div role="group" aria-label={t('search.kinds')} className="flex flex-wrap gap-1.5">
          {SEARCH_KINDS.map((kind) => {
            const Icon = KIND_ICON[kind]
            const on = kinds.includes(kind)
            return (
              <button
                key={kind}
                type="button"
                aria-pressed={on}
                onClick={() => toggleKind(kind)}
                className={cn(
                  'inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-sm font-medium text-fg-muted hover:text-fg pointer-coarse:h-11 [&_svg]:size-3.5',
                  on && 'border-accent bg-accent-soft text-accent-soft-fg hover:text-accent-soft-fg',
                )}
              >
                <Icon aria-hidden />
                {t(`search.kind.${kind}`)}
              </button>
            )
          })}
        </div>
        <div className="flex flex-wrap items-end gap-3">
          <Segmented aria-label={t('search.scope')} value={input.scope} onValueChange={(v) => set({ scope: v === 'all' ? null : v })}>
            {SCOPES.map((scope) => (
              <SegmentedItem key={scope} value={scope}>
                {t(`search.scopes.${scope}`)}
              </SegmentedItem>
            ))}
          </Segmented>
          <Choice label={t('search.period')} value={span} options={SPANS} prefix="search.spans" onChange={(v) => set({ span: v === 'any' ? null : v })} />
          {span === 'custom' && (
            <>
              <DateField id="search-since" label={t('search.since')} value={params.get('since') ?? ''} onChange={(v) => set({ since: v })} />
              <DateField id="search-until" label={t('search.until')} value={params.get('until') ?? ''} onChange={(v) => set({ until: v })} />
            </>
          )}
          <Choice label={t('search.sort')} value={input.sort} options={SORTS} prefix="search.sorts" onChange={(v) => set({ sort: v === 'relevance' ? null : v })} />
          {input.sort === 'timeline' && (
            <Choice
              label={t('search.bucket')}
              value={input.period ?? 'auto'}
              options={['auto', ...searchPeriod.options]}
              prefix="search.periods"
              onChange={(v) => set({ period: v === 'auto' ? null : v })}
            />
          )}
          <Choice label={t('search.mode')} value={input.mode} options={MODES} prefix="search.modes" onChange={(v) => set({ mode: v })} />
        </div>
      </div>

      <div className="mt-5" aria-busy={search.isFetching}>
        {!deferred ? (
          <EmptyState icon={<Search />} title={t('search.start.title')}>
            {t('search.start.body')}
          </EmptyState>
        ) : search.isPending ? (
          <SkeletonList rows={6} label={t('common.loading')} />
        ) : search.isError ? (
          <ErrorState message={errorMessage(search.error, t)} onRetry={() => void search.refetch()} retrying={search.isFetching} />
        ) : (
          <div className="grid gap-4">
            <Legs legs={search.data.legs} />
            {search.data.hits.length === 0 ? (
              <EmptyState compact icon={<SearchX />} title={t('search.empty.title')}>
                {t('search.empty.body')}
              </EmptyState>
            ) : search.data.timeline ? (
              <Timeline buckets={search.data.timeline.buckets} undated={search.data.timeline.undated} period={search.data.timeline.period} hits={search.data.hits} query={deferred} />
            ) : (
              <section aria-labelledby="search-results">
                <SectionTitle id="search-results" count={search.data.total}>
                  {t('search.results')}
                </SectionTitle>
                <Hits hits={search.data.hits} query={deferred} label={t('search.results')} />
              </section>
            )}
          </div>
        )}
      </div>
    </Page>
  )
}

function Choice<T extends string>({ label, value, options, prefix, onChange }: { label: string; value: T; options: readonly T[]; prefix: string; onChange: (value: T) => void }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-1">
      <span className="text-xs font-medium text-fg-muted">{label}</span>
      <Select value={value} onValueChange={(v) => onChange(v as T)}>
        <SelectTrigger aria-label={label} className="h-8 w-auto min-w-32 pointer-coarse:h-11">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {options.map((option) => (
            <SelectItem key={option} value={option}>
              {t(`${prefix}.${String(option)}` as string)}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  )
}

function DateField({ id, label, value, onChange }: { id: string; label: string; value: string; onChange: (value: string) => void }) {
  return (
    <div className="grid gap-1">
      <Label htmlFor={id} className="text-xs font-medium text-fg-muted">
        {label}
      </Label>
      <Input id={id} type="date" value={value} onChange={(e) => onChange(e.target.value)} className="w-auto" />
    </div>
  )
}

const LEG_TONE = { ok: 'neutral', degraded: 'warning', skipped: 'outline', failed: 'danger' } as const

/** Each source of the search with its hit count; sources that could not answer fully say why. */
function Legs({ legs }: { legs: SearchLeg[] }) {
  const { t } = useTranslation()
  return (
    <ul aria-label={t('search.sources')} className="flex flex-wrap gap-1.5">
      {legs.map((leg) => {
        const name = t(`search.leg.${leg.kind}.${leg.scope}`, { defaultValue: t(`search.kind.${leg.kind}`) })
        const why = leg.status === 'failed' ? leg.code : leg.reason
        const detail =
          leg.status === 'ok'
            ? String(leg.count)
            : `${t(`search.status.${leg.status}`)}${why ? ` · ${t(`search.reasons.${why}`, { defaultValue: why.replaceAll('_', ' ') })}` : ''}`
        return (
          <li key={`${leg.kind}-${leg.scope}`}>
            <Badge tone={LEG_TONE[leg.status]} title={detail}>
              {name}: {detail}
            </Badge>
          </li>
        )
      })}
    </ul>
  )
}

function Hits({ hits, query, label }: { hits: SearchHit[]; query: string; label: string }) {
  return (
    <ul className="divide-y rounded-lg border bg-surface" aria-label={label}>
      {hits.map((hit) => (
        <li key={`${hit.kind}:${hit.scope}:${hit.id}`}>
          <HitRow hit={hit} query={query} />
        </li>
      ))}
    </ul>
  )
}

function HitRow({ hit, query }: { hit: SearchHit; query: string }) {
  const { t } = useTranslation()
  const Icon = KIND_ICON[hit.kind]
  return (
    <Link to={hitPath(hit, query)} className="flex gap-3 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2">
      <Icon aria-hidden className="mt-0.5 size-4 shrink-0 text-fg-muted" />
      <span className="grid min-w-0 flex-1 gap-1">
        <span className={cn('line-clamp-2 font-medium', hit.kind === 'ast' && 'font-mono')}>{hit.title || hit.id}</span>
        {hit.snippet &&
          (hit.kind === 'ast' ? (
            <span className="line-clamp-2 font-mono text-xs text-fg-muted">{hit.snippet}</span>
          ) : (
            <InlineMarkdown className="line-clamp-2 text-sm text-fg-muted">{hit.snippet}</InlineMarkdown>
          ))}
        <span className="flex flex-wrap items-center gap-2 text-sm text-fg-muted">
          <Badge tone="outline">{t(`search.kind.${hit.kind}`)}</Badge>
          {hit.scope === 'user' && <Badge tone="accent">{t('search.personal')}</Badge>}
          {hit.updated_at && <RelativeTime value={hit.updated_at} className="ml-auto" />}
        </span>
      </span>
    </Link>
  )
}

/** Matches grouped by when they last changed, oldest first, each period with its counts per kind. */
function Timeline({ buckets, undated, period, hits, query }: { buckets: SearchBucket[]; undated?: SearchBucket; period: SearchPeriod; hits: SearchHit[]; query: string }) {
  const { t, i18n } = useTranslation()
  const byKey = new Map(hits.map((hit) => [`${hit.kind}:${hit.id}`, hit]))
  const most = Math.max(1, ...buckets.map((bucket) => bucket.count))
  const groups: Array<{ key: string; title: ReactNode; bucket: SearchBucket }> = buckets.map((bucket) => ({
    key: bucket.key ?? '',
    title: bucketTitle(bucket, period, i18n.language),
    bucket,
  }))
  if (undated) groups.push({ key: 'undated', title: t('search.undated'), bucket: undated })
  return (
    <section aria-labelledby="search-timeline" className="grid gap-4">
      <SectionTitle id="search-timeline" count={hits.length}>
        {t('search.timeline', { period: t(`search.periods.${period}`) })}
      </SectionTitle>
      <ol className="grid gap-4" aria-label={t('search.timelineLabel')}>
        {groups.map(({ key, title, bucket }) => (
          <li key={key} className="grid gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="font-semibold">{title}</h3>
              <span className="tabular text-sm text-fg-muted">{t('search.bucketCount', { count: bucket.count })}</span>
              <span className="flex flex-wrap gap-1" aria-label={t('search.byKind')}>
                {Object.entries(bucket.kinds).map(([kind, count]) => (
                  <Badge key={kind} tone="neutral">
                    {t(`search.kind.${kind}`, { defaultValue: kind })} {count}
                  </Badge>
                ))}
              </span>
              {key !== 'undated' && (
                <span aria-hidden className="h-1.5 min-w-2 rounded-full bg-accent/60" style={{ width: `${Math.round((bucket.count / most) * 8)}rem` }} />
              )}
            </div>
            <Hits hits={bucket.ids.flatMap((id) => byKey.get(id) ?? [])} query={query} label={typeof title === 'string' ? title : key} />
          </li>
        ))}
      </ol>
    </section>
  )
}

function bucketTitle(bucket: SearchBucket, period: SearchPeriod, locale: string): string {
  const date = (value?: string) => (value ? new Date(`${value}T00:00:00Z`) : null)
  const start = date(bucket.start)
  const end = date(bucket.end)
  if (!start) return bucket.key ?? ''
  const format = (options: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(locale, { ...options, timeZone: 'UTC' })
  if (period === 'day') return format({ dateStyle: 'medium' }).format(start)
  if (period === 'month') return format({ month: 'long', year: 'numeric' }).format(start)
  return end ? `${format({ day: 'numeric', month: 'short' }).format(start)} – ${format({ dateStyle: 'medium' }).format(end)}` : (bucket.key ?? '')
}
