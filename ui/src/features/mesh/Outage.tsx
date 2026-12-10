import { useTranslation } from 'react-i18next'
import { Unplug, X } from 'lucide-react'
import { OUTAGE_MAX_DEPTH, type MeshOutageHit, type useMeshOutage } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'
import { byEffect, systemLabel, viaPath, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'

export type OutageTarget = { project: string; depth: number }

const DEPTHS = Array.from({ length: OUTAGE_MAX_DEPTH }, (_, i) => i + 1)

/** "What if it goes down?": the systems a failed node takes down or degrades, by effect and depth. */
export function OutageCard({
  target,
  outage,
  elements,
  onDepth,
  onSelect,
  onClear,
}: {
  target: OutageTarget
  outage: ReturnType<typeof useMeshOutage>
  elements: MeshElements
  onDepth: (depth: number) => void
  onSelect: (selection: MeshSelection) => void
  onClear: () => void
}) {
  const { t } = useTranslation()
  const restricted = t('mesh.restricted')
  // A previous answer is kept while a new depth loads, but never shown for another node.
  const data = outage.data?.origin.id === target.project ? outage.data : undefined
  const failed = elements.byKey.get(target.project)?.label ?? data?.origin.name ?? target.project
  const hits = data?.systems ?? []
  const down = hits.filter((hit) => hit.effect === 'down').length
  const degraded = hits.length - down

  return (
    <section aria-labelledby="mesh-outage-title" className="rounded-lg border border-danger/40 bg-surface">
      <header className="flex items-start gap-2 border-b px-4 py-3">
        <Unplug aria-hidden className="mt-0.5 size-4 shrink-0 text-danger" />
        <div className="min-w-0 flex-1">
          <h2 id="mesh-outage-title" className="text-base font-semibold">
            {t('mesh.outage.title')}
          </h2>
          <p className="break-all text-sm text-fg-muted">{t('mesh.outage.of', { system: failed })}</p>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t('mesh.outage.clear')} onClick={onClear}>
          <X />
        </Button>
      </header>
      <div className="p-4">
        <div className="mb-3 flex flex-wrap items-center gap-2">
          <label htmlFor="mesh-outage-depth" className="text-sm text-fg-muted">
            {t('mesh.outage.depth')}
          </label>
          <Select value={String(target.depth)} onValueChange={(v) => onDepth(Number(v))}>
            <SelectTrigger id="mesh-outage-depth" className="w-auto min-w-20" aria-label={t('mesh.outage.depth')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {DEPTHS.map((d) => (
                <SelectItem key={d} value={String(d)}>
                  {d}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {data && hits.length > 0 && (
            <p role="status" className="ml-auto text-sm">
              <span className="font-medium text-danger">{t('mesh.outage.down', { count: down })}</span>
              <span className="text-fg-subtle"> · </span>
              <span className="font-medium text-warning">{t('mesh.outage.degraded', { count: degraded })}</span>
            </p>
          )}
        </div>
        {outage.isError ? (
          <ErrorState compact message={errorMessage(outage.error, t)} onRetry={() => void outage.refetch()} retrying={outage.isFetching} />
        ) : !data ? (
          <SkeletonList rows={3} label={t('common.loading')} />
        ) : hits.length === 0 ? (
          <p className="text-sm text-fg-muted">{t('mesh.outage.none')}</p>
        ) : (
          <>
            <p className="mb-3 text-xs text-fg-subtle">{t('mesh.outage.help')}</p>
            <div className="grid gap-4" aria-busy={outage.isFetching}>
              {byEffect(hits).map(([effect, groups]) => (
                <div key={effect} className="grid gap-2">
                  <h3 className={cn('flex items-center gap-1.5 text-xs font-semibold uppercase tracking-wide', effect === 'down' ? 'text-danger' : 'text-warning')}>
                    {t(`mesh.outage.effects.${effect}`)}
                  </h3>
                  {groups.map(([depth, group]) => {
                    const name = t('mesh.outage.group', { effect: t(`mesh.outage.effects.${effect}`), depth: t('mesh.impact.depth', { count: depth }) })
                    return (
                      <div key={depth}>
                        <p className="mb-1 text-xs text-fg-muted">{t('mesh.impact.depth', { count: depth })}</p>
                        <ul aria-label={name} className="divide-y rounded-md border">
                          {group.map((hit) => (
                            <OutageRow key={hit.system.id} hit={hit} elements={elements} restricted={restricted} onSelect={onSelect} />
                          ))}
                        </ul>
                      </div>
                    )
                  })}
                </div>
              ))}
            </div>
          </>
        )}
      </div>
    </section>
  )
}

function OutageRow({ hit, elements, restricted, onSelect }: { hit: MeshOutageHit; elements: MeshElements; restricted: string; onSelect: (selection: MeshSelection) => void }) {
  const { t } = useTranslation()
  const node = elements.resolve({ system: hit.system.id })
  const via = viaPath(elements, hit.path, restricted)
  return (
    <li>
      <button
        type="button"
        disabled={!node}
        onClick={() => node && onSelect({ type: 'system', key: node.key })}
        className="flex w-full flex-col items-start px-3 py-2 text-left hover:bg-surface-2"
      >
        <span className="flex w-full items-center gap-2">
          <span className={hit.system.anonymous ? 'italic text-fg-muted' : 'font-medium'}>{systemLabel(hit.system, restricted)}</span>
          {hit.system.node !== 'project' && <Badge tone="outline">{t(`mesh.nodes.${hit.system.node}`)}</Badge>}
        </span>
        {via && <span className="text-xs text-fg-subtle">{t('mesh.impact.via', { path: via })}</span>}
      </button>
    </li>
  )
}

/** Starts the outage overlay for a node. */
export function OutageButton({ onClick }: { onClick: () => void }) {
  const { t } = useTranslation()
  return (
    <Button variant="secondary" size="sm" onClick={onClick}>
      <Unplug />
      {t('mesh.outage.button')}
    </Button>
  )
}
