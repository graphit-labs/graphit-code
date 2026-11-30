import type { ReactNode } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { ArrowDownLeft, ArrowUpRight, Waypoints } from 'lucide-react'
import { useAstSource, useImpact, useNeighborhood } from '@/api/queries'
import type { Entity, GraphNode, QueryResult } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { CopyButton } from '@/components/ui/copy-button'
import { Skeleton, SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { CodeView } from './CodeView'
import { symbolPath } from './paths'
import { SymbolIcon } from './SymbolIcon'

type Ref = { key: string; name: string; path: string; line: number | null; kind: string }

/** A symbol: its source with line numbers next to callers, callees and impact. */
export function SymbolView({ entity, query }: { entity: Entity; query: string }) {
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

function Source({ entity }: { entity: Entity }) {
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

function fromNode(node: GraphNode): Ref {
  const prop = (name: string) => {
    const value = node.properties.find((p) => p.name === name)?.value
    return value && 'value' in value ? String(value.value) : null
  }
  const line = prop('line_number')
  return { key: node.primary_key.value.value, name: prop('name') ?? node.primary_key.value.value, path: prop('path') ?? '', line: line ? Number(line) : null, kind: node.label }
}

function fromQuery(result: QueryResult): Ref[] {
  return result.rows.flatMap((row) => {
    const cell = row[0]
    if (cell?.type !== 'NODE') return []
    const value = cell.value as { label?: { value?: string }; properties?: { value?: Record<string, { value?: string }> } }
    const props = value.properties?.value ?? {}
    const key = props.entity_key?.value ?? props.uid?.value
    if (!key) return []
    const line = props.line_number?.value
    return [{ key, name: props.name?.value ?? key, path: props.path?.value ?? '', line: line ? Number(line) : null, kind: value.label?.value ?? '' }]
  })
}

function Relations({ entity, query }: { entity: Entity; query: string }) {
  const { t } = useTranslation()
  const hood = useNeighborhood(entity)
  const impact = useImpact(entity)

  const anchor = hood.data?.anchor
  const same = (a: { table: number; row: string }, b?: { table: number; row: string }) => !!b && a.table === b.table && a.row === b.row
  const node = (id: { table: number; row: string }) => hood.data?.nodes.find((n) => same(n.id, id))
  const callers = (hood.data?.edges ?? []).filter((e) => same(e.to, anchor)).flatMap((e) => (node(e.from) ? [fromNode(node(e.from)!)] : []))
  const callees = (hood.data?.edges ?? []).filter((e) => same(e.from, anchor)).flatMap((e) => (node(e.to) ? [fromNode(node(e.to)!)] : []))

  return (
    <aside aria-label={t('code.relations')} className="grid min-w-0 grid-cols-1 content-start gap-4">
      <RelationList
        title={t('code.callers')}
        hint={t('code.callersHint')}
        icon={<ArrowDownLeft />}
        state={hood}
        items={callers}
        empty={t('code.noCallers')}
        query={query}
      />
      <RelationList
        title={t('code.callees')}
        hint={t('code.calleesHint')}
        icon={<ArrowUpRight />}
        state={hood}
        items={callees}
        empty={t('code.noCallees')}
        query={query}
      />
      <RelationList
        title={t('code.impact')}
        hint={t('code.impactHint')}
        icon={<Waypoints />}
        state={impact}
        items={impact.data ? fromQuery(impact.data) : []}
        empty={t('code.noImpact')}
        query={query}
      />
    </aside>
  )
}

function RelationList({
  title,
  hint,
  icon,
  state,
  items,
  empty,
  query,
}: {
  title: string
  hint: string
  icon: ReactNode
  state: { isPending: boolean; isError: boolean; error: unknown; refetch: () => unknown; isFetching: boolean }
  items: Ref[]
  empty: string
  query: string
}) {
  const { t } = useTranslation()
  return (
    <section className="rounded-lg border bg-surface">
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
      {state.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} className="p-3" />
      ) : state.isError ? (
        <ErrorState compact className="m-2" message={errorMessage(state.error, t)} onRetry={() => void state.refetch()} retrying={state.isFetching} />
      ) : items.length === 0 ? (
        <p className="px-3 py-3 text-sm text-fg-muted">{empty}</p>
      ) : (
        <ul className="max-h-72 overflow-y-auto py-1 scrollbar-thin">
          {items.map((item) => (
            <li key={item.key}>
              <Link to={symbolPath(item.key, query)} className="block px-3 py-1.5 hover:bg-surface-2 focus-visible:-outline-offset-2 pointer-coarse:py-2.5">
                <span className="flex items-center gap-2">
                  <SymbolIcon kind={item.kind} className="size-3.5 shrink-0 text-fg-subtle" />
                  <span className="truncate font-mono text-sm font-medium">{item.name}</span>
                </span>
                <span className="block truncate pl-5.5 font-mono text-xs text-fg-muted" title={item.path}>
                  {item.path.split('/').pop()}
                  {item.line ? `:${item.line}` : ''}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
