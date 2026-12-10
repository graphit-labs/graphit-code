import { useTranslation } from 'react-i18next'
import { useMeshLookup, type MeshKnown } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import type { Conflict } from './editing'

/**
 * A write the daemon refused because it may mean a system already registered: what it said, the
 * systems it named (with their names from a lookup of the same text, or that lookup's answer when
 * the message names none), and the ways out: point at one of them, or confirm it is a different
 * system and write again.
 */
export function ConflictNotice({
  conflict,
  query,
  onChoose,
  onDistinct,
  pending = false,
}: {
  conflict: Conflict
  /** The text the write used (a target, name, alias or identity), looked up to name the candidates. */
  query: string
  onChoose?: (system: MeshKnown) => void
  onDistinct?: (ids: string[]) => void
  pending?: boolean
}) {
  const { t } = useTranslation()
  const lookup = useMeshLookup(query, undefined, query.trim() !== '')
  const found = lookup.data?.systems ?? []
  const wanted = conflict.code === 'resource_conflicts' ? 'resource' : undefined
  const candidates: MeshKnown[] = conflict.candidates.length
    ? conflict.candidates.map((c) => found.find((s) => s.id === c.id) ?? { id: c.id, node: c.node, name: c.name ?? null, aliases: [], mapped: true, match: 'similar' })
    : found.filter((s) => (wanted ? s.node === wanted : s.node !== 'resource'))
  const distinct = onDistinct && conflict.confirmable && candidates.length > 0

  return (
    <div role="alert" className="grid gap-2 rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-sm">
      <p className="font-medium text-fg">{t(`errors.${conflict.code}`)}</p>
      {conflict.message && <p className="break-words text-xs text-fg-muted">{conflict.message}</p>}
      {candidates.length > 0 && (
        <ul aria-label={t('mesh.conflict.candidates')} className="grid gap-1">
          {candidates.map((system) => (
            <li key={system.id} className="flex items-center gap-2 rounded-sm bg-surface px-2 py-1">
              <span className="min-w-0 flex-1">
                <span className="block truncate font-medium">{system.name ?? system.id}</span>
                <span className="flex flex-wrap items-center gap-1 text-xs text-fg-muted">
                  <span className="truncate font-mono">{system.id}</span>
                  <Badge tone="outline">{t(`mesh.nodes.${system.node}`)}</Badge>
                </span>
              </span>
              {onChoose && (
                <Button variant="secondary" size="sm" disabled={pending} aria-label={t('mesh.conflict.useNamed', { system: system.name ?? system.id })} onClick={() => onChoose(system)}>
                  {t('mesh.conflict.use')}
                </Button>
              )}
            </li>
          ))}
        </ul>
      )}
      {distinct && (
        <div>
          <Button variant="secondary" size="sm" disabled={pending} onClick={() => onDistinct(candidates.map((c) => c.id))}>
            {t('mesh.conflict.distinct')}
          </Button>
        </div>
      )}
    </div>
  )
}
