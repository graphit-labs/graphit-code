import { useState, type ReactNode } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { ArrowDownLeft, ArrowUpRight, Waypoints } from 'lucide-react'
import { useAstSource, useReach } from '@/api/queries'
import type { Impact, SymbolEntity } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { CopyButton } from '@/components/ui/copy-button'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Skeleton, SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { CodeView } from './CodeView'
import { symbolPath } from './paths'
import { SymbolIcon } from './SymbolIcon'

/** A symbol: its source with line numbers next to callers, callees and impact. */
export function SymbolView({ entity, query }: { entity: SymbolEntity; query: string }) {
  const { t } = useTranslation()
  const lines = entity.start_line ? `${entity.start_line}${entity.end_line && entity.end_line !== entity.start_line ? `–${entity.end_line}` : ''}` : null
  const location = `${entity.path}${entity.start_line ? `:${entity.start_line}` : ''}`

  return (
    <article className="@container grid gap-4">
      <header className="grid gap-1.5">
        <div className="flex flex-wrap items-center gap-2">
          <SymbolIcon kind={entity.kind} className="size-5 text-accent" />
          <h1 className="min-w-0 break-all font-mono text-lg font-semibold">{entity.name}</h1>
          <Badge tone="outline">{t(`code.kinds.${entity.kind}`, { defaultValue: entity.kind })}</Badge>
          {entity.language && <Badge>{entity.language}</Badge>}
        </div>
        <div className="flex min-w-0 items-center gap-1 text-sm text-fg-muted">
          <span className="flex min-w-0 font-mono" title={location}>
            <span className="truncate">{entity.path}</span>
            {lines && <span className="shrink-0">:{lines}</span>}
          </span>
          <CopyButton value={location} label={t('code.copyLocation')} />
        </div>
      </header>

      <div className="grid gap-4 @3xl:grid-cols-[minmax(0,1fr)_17rem] @5xl:grid-cols-[minmax(0,1fr)_20rem]">
        <Source entity={entity} />
        <Relations entity={entity} query={query} />
      </div>
    </article>
  )
}

function Source({ entity }: { entity: SymbolEntity }) {
  const { t } = useTranslation()
  const source = useAstSource(entity)
  if (source.isPending) {
    return (
      <div role="status" aria-label={t('common.loading')} className="grid h-80 content-start gap-2 rounded-lg border bg-code-bg p-4">
        {Array.from({ length: 10 }, (_, i) => (
          <Skeleton key={i} className="h-3.5" style={{ width: `${30 + ((i * 37) % 60)}%` }} />
        ))}
      </div>
    )
  }
  if (source.isError) {
    return <ErrorState title={t('code.sourceFailed')} message={errorMessage(source.error, t)} onRetry={() => void source.refetch()} retrying={source.isFetching} />
  }
  const { selection } = source.data
  return (
    <CodeView
      code={selection.source}
      path={entity.path}
      firstLine={selection.start_line ?? 1}
      highlight={entity.start_line ? { start: entity.start_line, end: entity.end_line ?? entity.start_line } : undefined}
      label={t('code.sourceOf', { name: entity.name })}
      className="max-h-[55dvh] min-h-64 @3xl:max-h-[calc(100dvh-13rem)]"
    />
  )
}

const DEPTHS = [1, 2, 3] as const

function Relations({ entity, query }: { entity: SymbolEntity; query: string }) {
  const { t } = useTranslation()
  const [depth, setDepth] = useState<number>(2)
  const callers = useReach(entity.entity_key, entity.kind, 'incoming', 1)
  const callees = useReach(entity.entity_key, entity.kind, 'outgoing', 1)
  const impact = useReach(entity.entity_key, entity.kind, 'incoming', depth)
  // Projects whose languages produce no call graph say so once instead of three empty lists.
  if (callers.data?.status === 'no_relations') {
    return (
      <aside aria-label={t('code.relations')} className="h-fit rounded-lg border bg-surface p-4 text-sm text-fg-muted">
        <p className="mb-1 font-medium text-fg">{t('code.noGraph.title')}</p>
        <p>{t('code.noGraph.body')}</p>
      </aside>
    )
  }
  return (
    <aside aria-label={t('code.relations')} className="grid min-w-0 grid-cols-1 content-start gap-4">
      <RelationList title={t('code.callers')} hint={t('code.callersHint')} icon={<ArrowDownLeft />} state={callers} empty={t('code.noCallers')} query={query} />
      <RelationList title={t('code.callees')} hint={t('code.calleesHint')} icon={<ArrowUpRight />} state={callees} empty={t('code.noCallees')} query={query} />
      <RelationList
        title={t('code.impact')}
        hint={t('code.impactHint', { count: depth })}
        icon={<Waypoints />}
        state={impact}
        empty={t('code.noImpact')}
        query={query}
        showDistance
        control={
          <Segmented aria-label={t('code.depth')} value={String(depth)} onValueChange={(value) => setDepth(Number(value))} className="h-7 pointer-coarse:h-11">
            {DEPTHS.map((d) => (
              <SegmentedItem key={d} value={String(d)} aria-label={t('code.hops', { count: d })} className="px-2 tabular">
                {d}
              </SegmentedItem>
            ))}
          </Segmented>
        }
      />
    </aside>
  )
}

function RelationList({
  title,
  hint,
  icon,
  state,
  empty,
  query,
  control,
  showDistance = false,
}: {
  title: string
  hint: string
  icon: ReactNode
  state: { data?: Impact; isPending: boolean; isError: boolean; error: unknown; refetch: () => unknown; isFetching: boolean }
  empty: string
  query: string
  control?: ReactNode
  showDistance?: boolean
}) {
  const { t } = useTranslation()
  const items = state.data?.items ?? []
  return (
    <section className="min-w-0 rounded-lg border bg-surface">
      <header className="flex items-center gap-2 border-b px-3 py-2">
        <span aria-hidden className="text-fg-muted [&_svg]:size-4">
          {icon}
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-base font-semibold">{title}</h2>
          <p className="truncate text-xs text-fg-muted">{hint}</p>
        </div>
        {!state.isPending && !state.isError && <span className="tabular text-sm text-fg-muted">{items.length}</span>}
      </header>
      {control && (
        <div className="flex items-center justify-between gap-2 border-b px-3 py-1.5 text-sm text-fg-muted">
          <span>{t('code.depth')}</span>
          {control}
        </div>
      )}
      {state.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} className="p-3" />
      ) : state.isError ? (
        <ErrorState compact className="m-2" message={errorMessage(state.error, t)} onRetry={() => void state.refetch()} retrying={state.isFetching} />
      ) : items.length === 0 ? (
        <p className="px-3 py-3 text-sm text-fg-muted">{empty}</p>
      ) : (
        <ul className="max-h-72 overflow-y-auto py-1 scrollbar-thin" aria-busy={state.isFetching}>
          {items.map((item) => (
            <li key={item.entity_key}>
              <Link to={symbolPath(item.entity_key, query, item.kind)} className="block px-3 py-1.5 hover:bg-surface-2 focus-visible:-outline-offset-2 pointer-coarse:py-2.5">
                <span className="flex min-w-0 items-center gap-2">
                  <SymbolIcon kind={item.kind} className="size-3.5 shrink-0 text-fg-subtle" />
                  <span className="min-w-0 flex-1 truncate font-mono text-sm font-medium">{item.name}</span>
                  {showDistance && item.distance && item.distance > 1 ? (
                    <span className="shrink-0 text-xs text-fg-subtle tabular">{t('code.hops', { count: item.distance })}</span>
                  ) : null}
                </span>
                <span className="block truncate pl-5.5 font-mono text-xs text-fg-muted" title={item.path}>
                  {item.path.split('/').pop()}
                  {item.start_line ? `:${item.start_line}` : ''}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
