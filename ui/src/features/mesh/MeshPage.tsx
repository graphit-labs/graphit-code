import { useCallback, useMemo, useState } from 'react'
import { useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Bot, Network, Plus } from 'lucide-react'
import { EDGE_STATUSES, isEmptyMeshFile, MESH_KINDS, OUTAGE_DEPTH, useMeshFile, useMeshGraph, useMeshImpact, useMeshOutage, type EdgeStatus, type MeshKind, type MeshVersionMode, type MeshWriteSelection } from '@/api/mesh'
import { useCapabilities } from '@/api/queries'
import { useProjectState } from '@/app/project'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Page, PageHeader } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { RelationDialog } from './dialogs'
import { buildElements, hiddenIds, impactHighlight, matchSystems, outageHighlight, type MeshFilters } from './elements'
import { EdgePanel } from './EdgePanel'
import { HistoryButton, PastBanner } from './History'
import { ImpactCard } from './Impact'
import { Issues } from './Issues'
import { MeshGraph, type MeshSelection } from './MeshGraph'
import { OutageCard, type OutageTarget } from './Outage'
import { ResourcePanel } from './ResourcePanel'
import { NoSelection, SystemPanel, type ImpactTarget } from './SystemPanel'
import { SystemSearch, Toolbar } from './Toolbar'

const GRAPH_HEIGHT = 'h-[min(68dvh,46rem)] min-h-80'

function list<T extends string>(value: string | null, allowed: readonly T[]): T[] {
  return (value ?? '').split(',').filter((item): item is T => (allowed as readonly string[]).includes(item))
}

/**
 * Mesh: how the systems (Graphit projects) and the resources and outside systems they use depend
 * on each other, per version, as agents record it in each project's `.graphit/mesh.yaml` while
 * they work. A graph of systems and their relations, a panel for the selected system or relation
 * (with its mesh file to edit, locally), "what if it goes down?" and "what if this changes?"
 * overlays, and the relations that need attention. The URL keeps the version mode, filters and
 * selection.
 */
export function MeshPage() {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const { project, loading } = useProjectState()
  // The local mesh is resolved over this machine's projects; a Broker's needs none of them.
  const local = useCapabilities().data?.mode === 'local'
  const unlisted = local && !project && !loading
  const mode: MeshVersionMode = params.get('mode') === 'all' ? 'all' : 'default'
  const kinds = list<MeshKind>(params.get('kinds'), MESH_KINDS)
  const statuses = list<EdgeStatus>(params.get('statuses'), EDGE_STATUSES)
  // A past moment shows the whole mesh as it was then; without one, the latest.
  const moment = params.get('at')
  const at = moment && !Number.isNaN(Date.parse(moment)) ? moment : undefined
  const graph = useMeshGraph(mode, at)
  // One overlay at a time: the impact of a contract change, or an outage.
  const [impactTarget, setImpact] = useState<ImpactTarget | null>(null)
  const [outageTarget, setOutage] = useState<OutageTarget | null>(null)
  const impact = useMeshImpact(impactTarget ? { ...impactTarget, at } : undefined)
  const outage = useMeshOutage(outageTarget ? { ...outageTarget, at } : undefined)
  const setImpactTarget = useCallback((target: ImpactTarget | null) => {
    setOutage(null)
    setImpact(target)
  }, [])
  const setOutageTarget = useCallback((target: OutageTarget | null) => {
    setImpact(null)
    setOutage(target)
  }, [])

  const set = useCallback(
    (changes: Record<string, string | null>) => {
      setParams(
        (current) => {
          const next = new URLSearchParams(current)
          for (const [key, value] of Object.entries(changes)) {
            if (value) next.set(key, value)
            else next.delete(key)
          }
          return next
        },
        { replace: true },
      )
    },
    [setParams],
  )

  const setAt = useCallback(
    (next: string | null) => {
      setImpactTarget(null)
      setOutageTarget(null)
      set({ at: next })
    },
    [set, setImpactTarget, setOutageTarget],
  )

  const restricted = t('mesh.restricted')
  const elements = useMemo(() => (graph.data ? buildElements(graph.data, restricted) : undefined), [graph.data, restricted])
  const kindsKey = kinds.join(',')
  const statusesKey = statuses.join(',')
  const filters = useMemo<MeshFilters>(() => ({ kinds: list(kindsKey, MESH_KINDS), statuses: list(statusesKey, EDGE_STATUSES) }), [kindsKey, statusesKey])
  const hidden = useMemo(() => (elements ? hiddenIds(elements, filters) : new Set<string>()), [elements, filters])

  // Selection lives in the URL: `system` (+ `version`) or `edge`.
  const systemId = params.get('system')
  const version = params.get('version') ?? undefined
  const edgeId = params.get('edge')
  const selectedNode = elements && systemId ? elements.resolve({ system: systemId }) : undefined
  const selection = useMemo<MeshSelection>(
    () => (selectedNode ? { type: 'system', key: selectedNode.key } : edgeId ? { type: 'edge', id: edgeId } : null),
    [selectedNode, edgeId],
  )
  const selectedSystem = selectedNode ? graph.data?.systems.find((s) => s.id === selectedNode.key) : undefined
  const selectedEdge = edgeId ? elements?.links.find((link) => link.id === edgeId)?.edge : undefined

  const onSelect = useCallback(
    (next: MeshSelection) => {
      if (!next) return set({ system: null, version: null, edge: null })
      if (next.type === 'edge') return set({ system: null, version: null, edge: next.id })
      const node = elements?.byKey.get(next.key)
      if (!node || node.ghost) return
      // The panel opens the system's default version; its selector reads the others.
      set({ system: node.key, version: null, edge: null })
    },
    [elements, set],
  )

  const highlight = useMemo(() => (impactTarget && impact.data ? impactHighlight(impact.data) : null), [impactTarget, impact.data])
  // The previous answer stays drawn while a new depth loads; another node's never does.
  const outageData = outageTarget && outage.data?.origin.id === outageTarget.project ? outage.data : undefined
  const outageMarks = useMemo(() => (outageData ? outageHighlight(outageData) : null), [outageData])
  const scope = graph.data?.scope ?? 'local'
  // The project this page was opened for: invited to record its first relation while its mesh file is empty.
  const editable = scope === 'local' && !at
  const own = editable && project ? graph.data?.systems.find((s) => s.id === project.id && s.mapped) : undefined
  const ownSelection: MeshWriteSelection | undefined = graph.data && editable && project ? { project: project.id, ...(project.version ? { version: project.version } : {}) } : undefined
  const [adding, setAdding] = useState(false)
  const find = useCallback((text: string) => (graph.data && elements ? matchSystems(graph.data, elements, text) : []), [graph.data, elements])

  const empty = graph.data && graph.data.systems.length === 0

  return (
    <Page wide>
      <PageHeader
        title={t('mesh.title')}
        description={t('mesh.description')}
        meta={
          graph.data && (
            <>
              <Badge tone="outline">{t(`mesh.scope.${graph.data.scope}`)}</Badge>
              <span>{t('mesh.counts', { systems: graph.data.systems.length, edges: graph.data.edges.length })}</span>
            </>
          )
        }
      />

      {at && <PastBanner at={at} onLatest={() => setAt(null)} />}
      {unlisted ? (
        <ProjectGate>{null}</ProjectGate>
      ) : graph.isError && !graph.data ? (
        <ErrorState message={errorMessage(graph.error, t)} onRetry={() => void graph.refetch()} retrying={graph.isFetching} />
      ) : (
        <>
          <Toolbar
            mode={mode}
            onMode={(m) => {
              setImpactTarget(null)
              setOutageTarget(null)
              set({ mode: m === 'all' ? m : null })
            }}
            kinds={kinds}
            onKinds={(next) => set({ kinds: next.join(',') || null })}
            statuses={statuses}
            onStatuses={(next) => set({ statuses: next.join(',') || null })}
            onClear={() => set({ kinds: null, statuses: null })}
            search={<SystemSearch find={find} onPick={(node) => onSelect({ type: 'system', key: node.key })} />}
            history={
              <HistoryButton
                at={at}
                onAt={setAt}
                // A removed entry opens its system as it was when it last had it.
                onOpenHit={(hit) => {
                  setImpactTarget(null)
                  setOutageTarget(null)
                  set({ at: hit.current ? null : hit.last.recorded_at, system: hit.system.id, version: hit.version, edge: null })
                }}
              />
            }
          />
          {graph.isPending ? (
            <div role="status" aria-label={t('common.loading')}>
              <Skeleton className={GRAPH_HEIGHT} />
            </div>
          ) : empty ? (
            <div className="rounded-lg border bg-surface">
              <EmptyState
                icon={<Network />}
                title={t(at ? 'mesh.history.emptyTitle' : 'mesh.empty.title')}
                action={
                  ownSelection && (
                    <Button variant="primary" onClick={() => setAdding(true)}>
                      <Plus />
                      {t('mesh.editor.empty.add')}
                    </Button>
                  )
                }
              >
                <p>{t(at ? 'mesh.history.emptyBody' : 'mesh.empty.body')}</p>
                <p className="mt-2" hidden={!!at}>
                  {t('mesh.empty.file')} <code className="rounded-sm bg-surface-2 px-1 font-mono text-xs text-fg">.graphit/mesh.yaml</code>
                </p>
              </EmptyState>
            </div>
          ) : (
            elements && (
              <>
                {own && <EmptyFileCallout selection={{ project: own.id, ...(project?.version ? { version: project.version } : {}) }} name={own.name ?? own.id} onAdd={() => setAdding(true)} />}
                <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_26rem] 2xl:grid-cols-[minmax(0,1fr)_28rem]" aria-busy={graph.isFetching}>
                  <MeshGraph elements={elements} hidden={hidden} selection={selection} impact={highlight} outage={outageMarks} onSelect={onSelect} className={GRAPH_HEIGHT} />
                  <aside aria-label={t('mesh.panel.label')} className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-4 xl:max-h-[min(68dvh,46rem)] xl:overflow-y-auto xl:scrollbar-thin">
                    {outageTarget && (
                      <OutageCard
                        target={outageTarget}
                        outage={outage}
                        elements={elements}
                        onDepth={(depth) => setOutageTarget({ ...outageTarget, depth })}
                        onSelect={onSelect}
                        onClear={() => setOutageTarget(null)}
                      />
                    )}
                    {impactTarget && <ImpactCard target={impactTarget} impact={impact} elements={elements} onSelect={onSelect} onClear={() => setImpactTarget(null)} />}
                    {selectedSystem && selectedSystem.node !== 'project' ? (
                      <ResourcePanel
                        key={selectedSystem.id}
                        system={selectedSystem}
                        elements={elements}
                        onSelect={onSelect}
                        onOutage={() => setOutageTarget({ project: selectedSystem.id, depth: outageTarget?.depth ?? OUTAGE_DEPTH })}
                        onClose={() => onSelect(null)}
                      />
                    ) : selectedSystem ? (
                      <SystemPanel
                        key={selectedSystem.id}
                        system={selectedSystem}
                        version={version}
                        onVersion={(v) => set({ version: v })}
                        currentProject={project?.id}
                        scope={scope}
                        at={at}
                        onAt={setAt}
                        onImpact={setImpactTarget}
                        onOutage={() => setOutageTarget({ project: selectedSystem.id, depth: outageTarget?.depth ?? OUTAGE_DEPTH })}
                        onClose={() => onSelect(null)}
                        elements={elements}
                        onSelect={onSelect}
                      />
                    ) : selectedEdge ? (
                      <EdgePanel edge={selectedEdge} elements={elements} onSelect={onSelect} scope={editable ? scope : 'broker'} />
                    ) : (
                      !impactTarget && !outageTarget && <NoSelection />
                    )}
                  </aside>
                </div>
                <Issues elements={elements} versions={mode === 'all'} selected={edgeId ?? undefined} onSelect={onSelect} />
              </>
            )
          )}
        </>
      )}
      {ownSelection && <RelationDialog open={adding} onOpenChange={setAdding} selection={ownSelection} systemName={project?.name ?? ''} />}
    </Page>
  )
}

/** Shown while the current project's mesh file records nothing: agents fill it as they work, and people can start it here. */
function EmptyFileCallout({ selection, name, onAdd }: { selection: MeshWriteSelection; name: string; onAdd: () => void }) {
  const { t } = useTranslation()
  const file = useMeshFile(selection.project, selection.version)
  if (!file.data || !isEmptyMeshFile(file.data.mesh)) return null
  return (
    <section aria-label={t('mesh.emptyFile.label')} className="mb-4 flex flex-wrap items-center gap-3 rounded-lg border border-dashed bg-surface px-4 py-3">
      <Bot aria-hidden className="size-5 shrink-0 text-fg-muted" />
      <div className="min-w-0 flex-1 basis-64">
        <p className="font-medium">{t('mesh.emptyFile.title', { system: name })}</p>
        <p className="text-sm text-fg-muted">{t('mesh.editor.empty.body')}</p>
      </div>
      <Button variant="primary" size="sm" onClick={onAdd}>
        <Plus />
        {t('mesh.editor.empty.add')}
      </Button>
    </section>
  )
}
