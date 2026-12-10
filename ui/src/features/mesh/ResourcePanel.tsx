import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Database, Globe, X } from 'lucide-react'
import type { MeshSystem } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { endpointLabel, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'
import { OutageButton } from './Outage'
import { EvidenceText, KindSwatch, StatusBadge } from './parts'

/**
 * A resource (database server, cache, broker…) or a system outside Graphit. Neither has a mesh
 * file of its own, so the panel is built from the graph: engine, owners and the system it is
 * local to, or the outside system's names and note, and who connects to it, with where.
 */
export function ResourcePanel({
  system,
  elements,
  onSelect,
  onOutage,
  onClose,
}: {
  system: MeshSystem
  elements: MeshElements
  onSelect: (selection: MeshSelection) => void
  onOutage: () => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const restricted = t('mesh.restricted')
  const resource = system.node === 'resource'
  const name = system.name ?? system.id
  const engines = system.labels.engine ?? []
  const owners = system.labels.owner ?? []
  const localTo = system.labels.local_to ?? []
  const inbound = elements.links.filter((link) => link.target === system.id).map((link) => link.edge)
  const consumers = new Set(inbound.map((edge) => edge.from.system)).size
  const Icon = resource ? Database : Globe

  return (
    <section aria-labelledby="mesh-system-title" className="rounded-lg border bg-surface">
      <header className="flex items-start gap-2 border-b px-4 py-3">
        <Icon aria-hidden className={resource ? 'mt-1 size-4 shrink-0 text-mesh-resource' : 'mt-1 size-4 shrink-0 text-fg-subtle'} />
        <div className="min-w-0 flex-1">
          <h2 id="mesh-system-title" className={resource ? 'break-all font-mono text-md font-semibold' : 'break-all text-md font-semibold'}>
            {name}
          </h2>
          <div className="mt-1 flex flex-wrap items-center gap-1.5">
            <Badge tone={resource ? 'accent' : 'outline'}>{t(`mesh.nodes.${system.node}`)}</Badge>
            {engines.map((engine) => (
              <Badge key={engine} tone="neutral" className="font-mono">
                {engine}
              </Badge>
            ))}
          </div>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t('mesh.system.close')} onClick={onClose}>
          <X />
        </Button>
      </header>
      <div className="grid gap-4 p-4 text-sm">
        <p className="text-fg-muted">{t(resource ? 'mesh.resource.help' : 'mesh.resource.externalHelp')}</p>
        {system.description && <p>{system.description}</p>}
        {!resource && (
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1.5">
            <Fact label={t('mesh.resource.id')}>
              <span className="break-all font-mono text-xs">{system.id}</span>
            </Fact>
            {system.aliases.length > 0 && (
              <Fact label={t('mesh.resource.aliases')}>
                {system.aliases.map((alias) => (
                  <span key={alias} className="font-mono text-xs">
                    {alias}
                  </span>
                ))}
              </Fact>
            )}
          </dl>
        )}
        <div>
          <OutageButton onClick={onOutage} />
        </div>
        {(owners.length > 0 || localTo.length > 0) && (
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1.5">
            {owners.length > 0 && (
              <Fact label={t('mesh.resource.owners')}>
                {owners.map((id) => (
                  <SystemButton key={id} id={id} elements={elements} onSelect={onSelect} />
                ))}
              </Fact>
            )}
            {localTo.length > 0 && (
              <Fact label={t('mesh.resource.localTo')}>
                {localTo.map((id) => (
                  <SystemButton key={id} id={id} elements={elements} onSelect={onSelect} />
                ))}
              </Fact>
            )}
          </dl>
        )}
        <div>
          <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">
            {t('mesh.resource.consumers')} <span className="tabular font-normal text-fg-subtle">{consumers}</span>
          </h3>
          {inbound.length === 0 ? (
            <p className="text-fg-muted">{t('mesh.resource.noConsumers')}</p>
          ) : (
            <ul aria-label={t('mesh.resource.consumers')} className="divide-y rounded-md border">
              {inbound.map((edge) => (
                <li key={edge.id} className="grid gap-1 px-3 py-2">
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                    <SystemButton id={edge.from.system} elements={elements} onSelect={onSelect} />
                    {edge.status !== 'resolved' && edge.status !== 'external' && <StatusBadge status={edge.status} />}
                  </div>
                  <button
                    type="button"
                    aria-label={t('mesh.resource.openRelation', { identity: edge.identity, system: endpointLabel(elements, edge.from, restricted) })}
                    onClick={() => onSelect({ type: 'edge', id: edge.id })}
                    className="flex min-w-0 items-center gap-1.5 rounded-sm text-left hover:underline"
                  >
                    <KindSwatch kind={edge.kind} className="size-2" />
                    <span className="break-all font-mono text-xs">{edge.identity}</span>
                  </button>
                  {edge.evidence.length > 0 && (
                    <ul aria-label={t('mesh.system.evidence')} className="grid gap-0.5">
                      {edge.evidence.map((ev) => (
                        <li key={`${ev.path}:${ev.start_line}`} className="flex min-w-0">
                          <EvidenceText evidence={ev} />
                        </li>
                      ))}
                    </ul>
                  )}
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    </section>
  )
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-fg-muted">{label}</dt>
      <dd className="flex flex-wrap gap-x-3">{children}</dd>
    </>
  )
}

function SystemButton({ id, elements, onSelect }: { id: string; elements: MeshElements; onSelect: (selection: MeshSelection) => void }) {
  const { t } = useTranslation()
  const node = elements.byKey.get(id)
  const label = node?.label ?? (id.startsWith('anon:') ? t('mesh.restricted') : id)
  if (!node) return <span>{label}</span>
  return (
    <Button variant="link" size="sm" className={node.anonymous ? 'italic text-fg-muted' : undefined} onClick={() => onSelect({ type: 'system', key: node.key })}>
      {label}
    </Button>
  )
}
