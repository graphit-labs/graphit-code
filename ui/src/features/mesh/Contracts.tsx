import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { GitCompareArrows } from 'lucide-react'
import { MESH_KINDS, type MeshEdge, type MeshKind } from '@/api/mesh'
import { Button } from '@/components/ui/button'
import { contractsInUse, endpointLabel, groupByKind, type MeshElements } from './elements'
import { KindSwatch } from './parts'

/**
 * "Contracts in use": a provider's interfaces other systems consume, by kind, with how many
 * consumers each has. Each one, or every interface of a kind, opens "What if this changes?".
 */
export function ContractsInUse({
  inbound,
  elements,
  onChange,
}: {
  inbound: MeshEdge[]
  elements: MeshElements
  /** An empty identity means every interface of the kind. */
  onChange: (kind: MeshKind, identity: string) => void
}) {
  const { t } = useTranslation()
  const restricted = t('mesh.restricted')
  const contracts = useMemo(() => contractsInUse(inbound), [inbound])

  return (
    <section aria-labelledby="mesh-contracts-title" className="mb-4">
      <h3 id="mesh-contracts-title" className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">
        {t('mesh.contracts.title')} <span className="tabular font-normal text-fg-subtle">{contracts.length}</span>
      </h3>
      {contracts.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('mesh.contracts.none')}</p>
      ) : (
        <div className="grid gap-2">
          {groupByKind(contracts, MESH_KINDS).map(([kind, group]) => (
            <div key={kind}>
              <div className="mb-1 flex items-center gap-1.5">
                <KindSwatch kind={kind} className="size-2" />
                <span className="flex-1 text-xs font-medium text-fg-muted">{t(`mesh.kinds.${kind}`)}</span>
                {group.length > 1 && (
                  <Button variant="link" size="sm" className="text-xs" onClick={() => onChange(kind, '')}>
                    {t('mesh.contracts.everyOfKind', { kind: t(`mesh.kinds.${kind}`) })}
                  </Button>
                )}
              </div>
              <ul aria-label={t('mesh.contracts.list', { kind: t(`mesh.kinds.${kind}`) })} className="divide-y rounded-md border">
                {group.map((contract) => {
                  const names = contract.consumers.map((id) => endpointLabel(elements, { system: id, version: '' }, restricted))
                  return (
                    <li key={contract.identity} className="flex items-start gap-2 px-3 py-2">
                      <div className="min-w-0 flex-1">
                        <p className="break-all font-mono text-sm">{contract.identity}</p>
                        <p className="mt-0.5 text-xs text-fg-muted" title={names.join(', ')}>
                          {t('mesh.contracts.consumers', { count: contract.consumers.length, names: names.slice(0, 3).join(', ') + (names.length > 3 ? ', …' : '') })}
                        </p>
                      </div>
                      <Button variant="ghost" size="sm" aria-label={t('mesh.contracts.run', { identity: contract.identity })} onClick={() => onChange(contract.kind, contract.identity)}>
                        <GitCompareArrows />
                        {t('mesh.contracts.button')}
                      </Button>
                    </li>
                  )
                })}
              </ul>
            </div>
          ))}
        </div>
      )}
    </section>
  )
}
