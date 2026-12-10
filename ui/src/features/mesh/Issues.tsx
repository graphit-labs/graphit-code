import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { CircleCheck } from 'lucide-react'
import { MESH_KINDS, type MeshKind } from '@/api/mesh'
import { SectionTitle } from '@/components/page'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { EmptyState } from '@/components/ui/states'
import { cn } from '@/lib/utils'
import { endpointLabel, ISSUE_STATUSES, isIssue, targetText, type IssueStatus, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'
import { KindSwatch, StatusBadge } from './parts'

type StatusFilter = 'all' | IssueStatus

/** Drift, unresolved and ambiguous relations: the ones someone should look at. */
export function Issues({
  elements,
  versions,
  selected,
  onSelect,
}: {
  elements: MeshElements
  /** Every version is shown: name each end's version. */
  versions: boolean
  selected: string | undefined
  onSelect: (selection: MeshSelection) => void
}) {
  const { t } = useTranslation()
  const [status, setStatus] = useState<StatusFilter>('all')
  const [kind, setKind] = useState<'all' | MeshKind>('all')
  const restricted = t('mesh.restricted')
  const issues = useMemo(() => elements.links.map((link) => link.edge).filter(isIssue), [elements])
  const shown = issues.filter((edge) => (status === 'all' || edge.status === status) && (kind === 'all' || edge.kind === kind))
  const count = (s: StatusFilter) => (s === 'all' ? issues.length : issues.filter((edge) => edge.status === s).length)

  return (
    <section aria-labelledby="mesh-issues" className="mt-6">
      <SectionTitle id="mesh-issues" count={issues.length}>
        {t('mesh.issues.title')}
      </SectionTitle>
      {issues.length === 0 ? (
        <div className="rounded-lg border bg-surface">
          <EmptyState compact icon={<CircleCheck />} title={t('mesh.issues.noneTitle')}>
            {t('mesh.issues.noneBody')}
          </EmptyState>
        </div>
      ) : (
        <>
          <div className="mb-2 flex flex-wrap items-center gap-2">
            <Segmented aria-label={t('mesh.issues.status')} value={status} onValueChange={(v) => setStatus(v as StatusFilter)}>
              {(['all', ...ISSUE_STATUSES] as const).map((s) => (
                <SegmentedItem key={s} value={s}>
                  {s === 'all' ? t('mesh.issues.all') : t(`mesh.statuses.${s}`)}
                  <span className="tabular text-xs text-fg-subtle">{count(s)}</span>
                </SegmentedItem>
              ))}
            </Segmented>
            <Select value={kind} onValueChange={(v) => setKind(v as 'all' | MeshKind)}>
              <SelectTrigger className="w-auto min-w-36" aria-label={t('mesh.issues.kind')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="all">{t('mesh.issues.allKinds')}</SelectItem>
                {MESH_KINDS.map((k) => (
                  <SelectItem key={k} value={k}>
                    {t(`mesh.kinds.${k}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          {shown.length === 0 ? (
            <p className="rounded-lg border bg-surface px-4 py-3 text-sm text-fg-muted">{t('mesh.issues.filtered')}</p>
          ) : (
            <ul aria-label={t('mesh.issues.title')} className="divide-y rounded-lg border bg-surface">
              {shown.map((edge) => (
                <li key={edge.id}>
                  <button
                    type="button"
                    aria-current={selected === edge.id ? 'true' : undefined}
                    onClick={() => onSelect({ type: 'edge', id: edge.id })}
                    className={cn('flex w-full flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5 text-left hover:bg-surface-2 aria-[current=true]:bg-accent-soft/60')}
                  >
                    <StatusBadge status={edge.status} />
                    <span className="flex min-w-0 flex-1 basis-56 items-center gap-1.5">
                      <KindSwatch kind={edge.kind} />
                      <span className="truncate font-mono text-sm">{edge.identity}</span>
                    </span>
                    <span className="text-sm text-fg-muted">
                      {endpointLabel(elements, edge.from, restricted, versions)} → {edge.to ? endpointLabel(elements, edge.to, restricted, versions) : <span className="font-mono">{targetText(edge)}</span>}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  )
}
