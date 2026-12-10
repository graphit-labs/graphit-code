import { useTranslation } from 'react-i18next'
import { Activity, X } from 'lucide-react'
import type { useMeshImpact } from '@/api/mesh'
import { Button } from '@/components/ui/button'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { byDepth, consumerEvidence, endpointLabel, systemLabel, viaPath, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'
import { EvidenceText, KindSwatch } from './parts'
import type { ImpactTarget } from './SystemPanel'

/**
 * "What if this changes?": systems reached from an interface through consumer edges, grouped by
 * depth; each direct consumer shows where it uses the interface.
 */
export function ImpactCard({
  target,
  impact,
  elements,
  onSelect,
  onClear,
}: {
  target: ImpactTarget
  impact: ReturnType<typeof useMeshImpact>
  elements: MeshElements
  onSelect: (selection: MeshSelection) => void
  onClear: () => void
}) {
  const { t } = useTranslation()
  const restricted = t('mesh.restricted')
  const provider = endpointLabel(elements, { system: target.project, version: target.version }, restricted, true)
  return (
    <section aria-labelledby="mesh-impact-title" className="rounded-lg border border-warning/40 bg-surface">
      <header className="flex items-start gap-2 border-b px-4 py-3">
        <Activity aria-hidden className="mt-0.5 size-4 shrink-0 text-warning" />
        <div className="min-w-0 flex-1">
          <h2 id="mesh-impact-title" className="text-base font-semibold">
            {t('mesh.impact.title')}
          </h2>
          <p className="mt-0.5 flex min-w-0 items-center gap-1.5 text-sm text-fg-muted">
            <KindSwatch kind={target.kind} className="size-2" />
            {target.identity ? <span className="break-all font-mono text-fg">{target.identity}</span> : <span className="text-fg">{t('mesh.contracts.everyOfKind', { kind: t(`mesh.kinds.${target.kind}`) })}</span>}
          </p>
          <p className="text-xs text-fg-subtle">{t('mesh.impact.of', { system: provider })}</p>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t('mesh.impact.clear')} onClick={onClear}>
          <X />
        </Button>
      </header>
      <div className="p-4">
        {impact.isPending ? (
          <SkeletonList rows={3} label={t('common.loading')} />
        ) : impact.isError ? (
          <ErrorState compact message={errorMessage(impact.error, t)} onRetry={() => void impact.refetch()} retrying={impact.isFetching} />
        ) : impact.data.systems.length === 0 ? (
          <p className="text-sm text-fg-muted">{t('mesh.impact.none')}</p>
        ) : (
          <>
            <p className="mb-2 text-sm text-fg-muted">{t('mesh.impact.count', { count: impact.data.systems.length })}</p>
            <div className="grid gap-3">
              {byDepth(impact.data.systems).map(([depth, hits]) => (
                <div key={depth}>
                  <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.impact.depth', { count: depth })}</h3>
                  <ul aria-label={t('mesh.impact.depth', { count: depth })} className="divide-y rounded-md border">
                    {hits.map((hit) => {
                      const node = elements.resolve({ system: hit.system.id })
                      const label = systemLabel(hit.system, restricted)
                      const via = viaPath(elements, hit.path, restricted)
                      const evidence = depth === 1 ? consumerEvidence(impact.data, hit.system.id) : []
                      return (
                        <li key={hit.system.id}>
                          <button
                            type="button"
                            disabled={!node}
                            onClick={() => node && onSelect({ type: 'system', key: node.key })}
                            className="flex w-full flex-col items-start px-3 py-2 text-left hover:bg-surface-2"
                          >
                            <span className={hit.system.anonymous ? 'italic text-fg-muted' : 'font-medium'}>{label}</span>
                            {via && <span className="text-xs text-fg-subtle">{t('mesh.impact.via', { path: via })}</span>}
                          </button>
                          {evidence.length > 0 && (
                            <ul aria-label={t('mesh.impact.usedAt', { system: label })} className="grid gap-0.5 px-3 pb-2">
                              {evidence.map((ev) => (
                                <li key={`${ev.path}:${ev.start_line}`} className="flex min-w-0">
                                  <EvidenceText evidence={ev} />
                                </li>
                              ))}
                            </ul>
                          )}
                        </li>
                      )
                    })}
                  </ul>
                </div>
              ))}
            </div>
          </>
        )}
      </div>
    </section>
  )
}
