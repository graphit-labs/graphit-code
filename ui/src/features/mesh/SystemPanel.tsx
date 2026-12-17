import { useTranslation } from 'react-i18next'
import { Activity, CircleDashed, Lock, X } from 'lucide-react'
import { MESH_KINDS, useMeshSystem, type MeshEdge, type MeshItem, type MeshScope, type MeshSystem, type MeshSystemDetail } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { errorMessage } from '@/lib/errors'
import { ContractsInUse } from './Contracts'
import { endpointLabel, groupByKind, systemLabel, type MeshElements } from './elements'
import { SystemHistory } from './History'
import { MeshEditor } from './MeshEditor'
import type { MeshSelection } from './MeshGraph'
import { OutageButton } from './Outage'
import { EvidenceText, KindSwatch, OriginBadge, StatusBadge } from './parts'

export type ImpactTarget = { project: string; version: string; kind: MeshItem['kind']; identity: string }

type Shared = {
  elements: MeshElements
  onSelect: (selection: MeshSelection) => void
}

/**
 * The selected system: what it provides and consumes, the contracts others use, its edges and
 * the evidence for them; in the local scope, its mesh file to edit. A project whose mesh is not
 * here is drawn from the systems that point at it.
 */
export function SystemPanel({
  system,
  version,
  onVersion,
  currentProject,
  scope,
  at,
  onAt,
  onImpact,
  onOutage,
  onClose,
  elements,
  onSelect,
}: Shared & {
  system: MeshSystem
  version: string | undefined
  onVersion: (version: string) => void
  currentProject: string | undefined
  scope: MeshScope
  /** The past moment the page shows; nothing is edited there. */
  at: string | undefined
  onAt: (at: string | null) => void
  onImpact: (target: ImpactTarget) => void
  onOutage: () => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const anonymous = system.anonymous
  const unmapped = !anonymous && !system.mapped
  const detail = useMeshSystem(anonymous || unmapped ? undefined : system.id, version ?? system.version ?? undefined, at)
  const title = systemLabel(system, t('mesh.restricted'))

  return (
    <section aria-labelledby="mesh-system-title" className="rounded-lg border bg-surface">
      <header className="flex items-start gap-2 border-b px-4 py-3">
        <div className="min-w-0 flex-1">
          <h2 id="mesh-system-title" className={anonymous ? 'flex items-center gap-1.5 text-md font-semibold italic text-fg-muted' : 'truncate text-md font-semibold'}>
            {anonymous && <Lock aria-hidden className="size-4" />}
            {title}
          </h2>
          {!anonymous && (
            <div className="mt-1 flex flex-wrap items-center gap-1.5">
              {system.id === currentProject && <Badge tone="accent">{t('mesh.system.current')}</Badge>}
              {unmapped && (
                <Badge tone="outline">
                  <CircleDashed />
                  {t('mesh.unmapped.badge')}
                </Badge>
              )}
              {Object.entries(system.labels).flatMap(([key, values]) =>
                values.map((value) => (
                  <Badge key={`${key}:${value}`} tone="outline">
                    {key}: {value}
                  </Badge>
                )),
              )}
            </div>
          )}
          {system.description && <p className="mt-2 text-sm text-fg-muted">{system.description}</p>}
          <div className="mt-2">
            <OutageButton onClick={onOutage} />
          </div>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t('mesh.system.close')} onClick={onClose}>
          <X />
        </Button>
      </header>

      {anonymous || unmapped ? (
        <div className="p-4">
          <p className="mb-4 text-sm text-fg-muted">{t(anonymous ? 'mesh.system.restrictedBody' : 'mesh.unmapped.body')}</p>
          {unmapped && <p className="mb-4 break-all font-mono text-xs text-fg-subtle">{system.id}</p>}
          <EdgeLists inbound={inboundOf(elements, system)} outbound={outboundOf(elements, system)} elements={elements} onSelect={onSelect} />
        </div>
      ) : (
        <div className="p-4">
          {system.versions.length > 1 && (
            <div className="mb-3 flex items-center gap-2">
              <label htmlFor="mesh-version" className="text-sm text-fg-muted">
                {t('mesh.system.version')}
              </label>
              <Select value={version ?? system.version ?? system.versions[0]} onValueChange={onVersion}>
                <SelectTrigger id="mesh-version" className="w-auto min-w-36 font-mono" aria-label={t('mesh.system.version')}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {system.versions.map((v) => (
                    <SelectItem key={v} value={v} className="font-mono">
                      {v}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          )}
          {system.versions.length <= 1 && system.version && (
            <p className="mb-3 text-sm text-fg-muted">
              {t('mesh.system.version')} <span className="font-mono text-fg">{system.version}</span>
            </p>
          )}
          {detail.isPending ? (
            <SkeletonList rows={5} label={t('common.loading')} />
          ) : detail.isError ? (
            <ErrorState compact message={errorMessage(detail.error, t)} onRetry={() => void detail.refetch()} retrying={detail.isFetching} />
          ) : (
            <>
              <Detail detail={detail.data} elements={elements} onSelect={onSelect} onImpact={onImpact} onAt={onAt} />
              {scope === 'local' && !at && detail.data.scope === 'local' && <MeshEditor selection={{ project: system.id, version: detail.data.document.version }} systemName={title} />}
            </>
          )}
        </div>
      )}
    </section>
  )
}

function inboundOf(elements: MeshElements, system: MeshSystem): MeshEdge[] {
  return elements.links.filter((link) => link.target === system.id).map((link) => link.edge)
}
function outboundOf(elements: MeshElements, system: MeshSystem): MeshEdge[] {
  return elements.links.filter((link) => link.source === system.id).map((link) => link.edge)
}

function Detail({ detail, elements, onSelect, onImpact, onAt }: Shared & { detail: MeshSystemDetail; onImpact: (target: ImpactTarget) => void; onAt: (at: string | null) => void }) {
  const { t } = useTranslation()
  const { document } = detail
  const evidence = [...document.interfaces, ...document.dependencies].flatMap((item) => item.evidence.map((ev) => ({ item, ev })))
  return (
    <>
      <ContractsInUse inbound={detail.inbound} elements={elements} onChange={(kind, identity) => onImpact({ project: document.project.id, version: document.version, kind, identity })} />
      <Tabs defaultValue="provides">
        <TabsList aria-label={t('mesh.system.sections')} className="mb-3 flex-wrap">
          <TabsTrigger value="provides" className="px-2">
            {t('mesh.system.provides')} <Count n={document.interfaces.length} />
          </TabsTrigger>
          <TabsTrigger value="consumes" className="px-2">
            {t('mesh.system.consumes')} <Count n={document.dependencies.length} />
          </TabsTrigger>
          <TabsTrigger value="edges" className="px-2">
            {t('mesh.system.edges')} <Count n={detail.inbound.length + detail.outbound.length} />
          </TabsTrigger>
          <TabsTrigger value="evidence" className="px-2">
            {t('mesh.system.evidence')} <Count n={evidence.length} />
          </TabsTrigger>
          <TabsTrigger value="history" className="px-2">
            {t('mesh.history.tab')}
          </TabsTrigger>
        </TabsList>

        <TabsContent value="provides">
          {document.interfaces.length === 0 ? (
            <p className="text-sm text-fg-muted">{t('mesh.system.noInterfaces')}</p>
          ) : (
            groupByKind(document.interfaces, MESH_KINDS).map(([kind, items]) => (
              <div key={kind} className="mb-3">
                <h3 className="mb-1 flex items-center gap-1.5 text-xs font-semibold uppercase tracking-wide text-fg-muted">
                  <KindSwatch kind={kind} />
                  {t(`mesh.kinds.${kind}`)}
                </h3>
                <ul aria-label={t(`mesh.kinds.${kind}`)} className="divide-y rounded-md border">
                  {items.map((item) => (
                    <li key={`${item.identity}:${item.role}`} className="flex items-start gap-2 px-3 py-2">
                      <div className="min-w-0 flex-1">
                        <p className="break-all font-mono text-sm">{item.identity}</p>
                        <ItemMeta item={item} />
                      </div>
                      <Button
                        variant="ghost"
                        size="sm"
                        aria-label={t('mesh.impact.run', { identity: item.identity })}
                        onClick={() => onImpact({ project: document.project.id, version: document.version, kind: item.kind, identity: item.identity })}
                      >
                        <Activity />
                        {t('mesh.impact.button')}
                      </Button>
                    </li>
                  ))}
                </ul>
              </div>
            ))
          )}
        </TabsContent>

        <TabsContent value="consumes">
          {document.dependencies.length === 0 ? (
            <p className="text-sm text-fg-muted">{t('mesh.system.noDependencies')}</p>
          ) : (
            <ul aria-label={t('mesh.system.consumes')} className="divide-y rounded-md border">
              {document.dependencies.map((item) => {
                const edge = detail.outbound.find((e) => e.kind === item.kind && e.identity === item.identity)
                const target = edge?.to ? endpointLabel(elements, edge.to, t('mesh.restricted'), true) : (item.target?.name ?? item.target?.project ?? item.target?.external)
                return (
                  <li key={`${item.kind}:${item.identity}`}>
                    <button
                      type="button"
                      disabled={!edge}
                      onClick={() => edge && onSelect({ type: 'edge', id: edge.id })}
                      className="flex w-full items-start gap-2 px-3 py-2 text-left hover:bg-surface-2 disabled:hover:bg-transparent"
                    >
                      <KindSwatch kind={item.kind} className="mt-1.5" />
                      <span className="min-w-0 flex-1">
                        <span className="block break-all font-mono text-sm">{item.identity}</span>
                        <span className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-fg-muted">
                          {edge ? <StatusBadge status={edge.status} /> : <Badge tone="outline">{t('mesh.system.notResolved')}</Badge>}
                          {!target && <span>{t('mesh.edge.noTarget')}</span>}
                          {target && (
                            <span>
                              {t('mesh.edge.to')} <span className="font-medium text-fg">{target}</span>
                            </span>
                          )}
                          {item.version && <span className="font-mono">{item.version}</span>}
                        </span>
                      </span>
                    </button>
                  </li>
                )
              })}
            </ul>
          )}
        </TabsContent>

        <TabsContent value="edges">
          <EdgeLists inbound={detail.inbound} outbound={detail.outbound} elements={elements} onSelect={onSelect} />
        </TabsContent>

        <TabsContent value="evidence">
          {evidence.length === 0 ? (
            <p className="text-sm text-fg-muted">{t('mesh.system.noEvidence')}</p>
          ) : (
            <ul aria-label={t('mesh.system.evidence')} className="divide-y rounded-md border">
              {evidence.map(({ item, ev }, index) => (
                <li key={index} className="grid gap-0.5 px-3 py-2">
                  <EvidenceText evidence={ev} />
                  <span className="flex items-center gap-1.5 text-xs text-fg-subtle">
                    <KindSwatch kind={item.kind} className="size-2" />
                    <span className="truncate font-mono">{item.identity}</span>
                  </span>
                </li>
              ))}
            </ul>
          )}
        </TabsContent>
        <TabsContent value="history">
          <SystemHistory project={document.project.id} version={document.version} shown={detail.revision?.revision} onAt={onAt} />
        </TabsContent>
      </Tabs>
    </>
  )
}

function Count({ n }: { n: number }) {
  return <span className="tabular text-xs text-fg-subtle">{n}</span>
}

function ItemMeta({ item }: { item: MeshItem }) {
  return (
    <div className="mt-1 flex flex-wrap items-center gap-1.5">
      {item.version && <Badge tone="neutral" className="font-mono">{item.version}</Badge>}
      <OriginBadge origin={item.origin} />
      {item.note && <span className="text-xs text-fg-muted">{item.note}</span>}
    </div>
  )
}

function EdgeLists({ inbound, outbound, elements, onSelect }: Shared & { inbound: MeshEdge[]; outbound: MeshEdge[] }) {
  const { t } = useTranslation()
  return (
    <div className="grid gap-4">
      {(['inbound', 'outbound'] as const).map((direction) => {
        const edges = direction === 'inbound' ? inbound : outbound
        return (
          <div key={direction}>
            <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">
              {t(`mesh.system.${direction}`)} <span className="tabular font-normal text-fg-subtle">{edges.length}</span>
            </h3>
            {edges.length === 0 ? (
              <p className="text-sm text-fg-muted">{t(`mesh.system.no_${direction}`)}</p>
            ) : (
              <ul aria-label={t(`mesh.system.${direction}`)} className="divide-y rounded-md border">
                {edges.map((edge) => {
                  const other = direction === 'inbound' ? endpointLabel(elements, edge.from, t('mesh.restricted'), true) : edge.to ? endpointLabel(elements, edge.to, t('mesh.restricted'), true) : t('mesh.edge.noTarget')
                  return (
                    <li key={edge.id}>
                      <button type="button" onClick={() => onSelect({ type: 'edge', id: edge.id })} className="flex w-full items-start gap-2 px-3 py-2 text-left hover:bg-surface-2">
                        <KindSwatch kind={edge.kind} className="mt-1.5" />
                        <span className="min-w-0 flex-1">
                          <span className="block break-all font-mono text-sm">{edge.identity}</span>
                          <span className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-fg-muted">
                            <StatusBadge status={edge.status} />
                            <span>
                              {t(direction === 'inbound' ? 'mesh.edge.from' : 'mesh.edge.to')} <span className="font-medium text-fg">{other}</span>
                            </span>
                          </span>
                        </span>
                      </button>
                    </li>
                  )
                })}
              </ul>
            )}
          </div>
        )
      })}
    </div>
  )
}

/** Shown in the panel when nothing is selected. */
export function NoSelection() {
  const { t } = useTranslation()
  return (
    <div className="rounded-lg border bg-surface">
      <EmptyState compact title={t('mesh.panel.idleTitle')}>
        {t('mesh.panel.idleBody')}
      </EmptyState>
    </div>
  )
}
