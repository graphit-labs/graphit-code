import { useCallback, useMemo, useState } from 'react'
import { useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Network } from 'lucide-react'
import { EDGE_STATUSES, MESH_KINDS, useMeshGraph, useMeshImpact, type EdgeStatus, type MeshKind, type MeshVersionMode } from '@/api/mesh'
import { useProject } from '@/app/project'
import { Page, PageHeader } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Skeleton } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { buildElements, hiddenIds, impactHighlight, matchSystems, type MeshFilters } from './elements'
import { EdgePanel } from './EdgePanel'
import { ImpactCard } from './Impact'
import { Issues } from './Issues'
import { MeshGraph, type MeshSelection } from './MeshGraph'
import { NoSelection, SystemPanel, type ImpactTarget } from './SystemPanel'
import { SystemSearch, Toolbar } from './Toolbar'

const GRAPH_HEIGHT = 'h-[min(68dvh,46rem)] min-h-80'

function list<T extends string>(value: string | null, allowed: readonly T[]): T[] {
  return (value ?? '').split(',').filter((item): item is T => (allowed as readonly string[]).includes(item))
}

/**
 * Mesh: how the systems (Graphit projects) depend on each other, per version. A graph of
 * systems and their relations, a panel for the selected system or relation, and the relations
 * that need attention. The URL keeps the version mode, filters and selection.
 */
export function MeshPage() {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const project = useProject()
  const mode: MeshVersionMode = params.get('mode') === 'all' ? 'all' : 'default'
  const kinds = list<MeshKind>(params.get('kinds'), MESH_KINDS)
  const statuses = list<EdgeStatus>(params.get('statuses'), EDGE_STATUSES)
  const graph = useMeshGraph(mode)
  const [impactTarget, setImpactTarget] = useState<ImpactTarget | null>(null)
  const impact = useMeshImpact(impactTarget ?? undefined)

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

  const highlight = useMemo(() => (impact.data ? impactHighlight(impact.data) : null), [impact.data])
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

      {graph.isError && !graph.data ? (
        <ErrorState message={errorMessage(graph.error, t)} onRetry={() => void graph.refetch()} retrying={graph.isFetching} />
      ) : (
        <>
          <Toolbar
            mode={mode}
            onMode={(m) => {
              setImpactTarget(null)
              set({ mode: m === 'all' ? m : null })
            }}
            kinds={kinds}
            onKinds={(next) => set({ kinds: next.join(',') || null })}
            statuses={statuses}
            onStatuses={(next) => set({ statuses: next.join(',') || null })}
            onClear={() => set({ kinds: null, statuses: null })}
            search={<SystemSearch find={find} onPick={(node) => onSelect({ type: 'system', key: node.key })} />}
          />
          {graph.isPending ? (
            <div role="status" aria-label={t('common.loading')}>
              <Skeleton className={GRAPH_HEIGHT} />
            </div>
          ) : empty ? (
            <div className="rounded-lg border bg-surface">
              <EmptyState icon={<Network />} title={t('mesh.empty.title')}>
                <p>{t('mesh.empty.body')}</p>
                <p className="mt-2">
                  {t('mesh.empty.declare')} <code className="rounded-sm bg-surface-2 px-1 font-mono text-xs text-fg">.graphit/mesh.yaml</code>
                </p>
              </EmptyState>
            </div>
          ) : (
            elements && (
              <>
                <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_26rem] 2xl:grid-cols-[minmax(0,1fr)_28rem]" aria-busy={graph.isFetching}>
                  <MeshGraph elements={elements} hidden={hidden} selection={selection} impact={highlight} onSelect={onSelect} className={GRAPH_HEIGHT} />
                  <aside aria-label={t('mesh.panel.label')} className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-4 xl:max-h-[min(68dvh,46rem)] xl:overflow-y-auto xl:scrollbar-thin">
                    {impactTarget && <ImpactCard target={impactTarget} impact={impact} elements={elements} onSelect={onSelect} onClear={() => setImpactTarget(null)} />}
                    {selectedSystem ? (
                      <SystemPanel
                        key={selectedSystem.id}
                        system={selectedSystem}
                        version={version}
                        onVersion={(v) => set({ version: v })}
                        currentProject={project?.id}
                        onImpact={setImpactTarget}
                        onClose={() => onSelect(null)}
                        elements={elements}
                        onSelect={onSelect}
                      />
                    ) : selectedEdge ? (
                      <EdgePanel edge={selectedEdge} elements={elements} onSelect={onSelect} />
                    ) : (
                      !impactTarget && <NoSelection />
                    )}
                  </aside>
                </div>
                <Issues elements={elements} versions={mode === 'all'} selected={edgeId ?? undefined} onSelect={onSelect} />
              </>
            )
          )}
        </>
      )}
    </Page>
  )
}
