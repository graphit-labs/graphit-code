import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowRight, Crosshair, EyeOff, X } from 'lucide-react'
import type { MeshEdge, MeshEndpoint, MeshScope, MeshWriteSelection } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { DeclarationDialog, type ProjectOption } from './Declarations'
import { DECLARATIONS_FILE, useDeclare } from './declare'
import { endpointLabel, targetText, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'
import { EvidenceText, KindBadge, StatusBadge } from './parts'

/**
 * One relation: who consumes what from whom, its status and the consumer's evidence. In the
 * local scope, a relation from a project can be fixed in its `.graphit/mesh.yaml`.
 */
export function EdgePanel({
  edge,
  elements,
  onSelect,
  scope = 'broker',
  projects = [],
}: {
  edge: MeshEdge
  elements: MeshElements
  onSelect: (selection: MeshSelection) => void
  scope?: MeshScope
  projects?: ProjectOption[]
}) {
  const { t } = useTranslation()
  const consumer = elements.resolve(edge.from)
  const editable = scope === 'local' && consumer?.type === 'project' && !consumer.anonymous
  const selection: MeshWriteSelection = { project: edge.from.system, version: edge.from.version }
  return (
    <section aria-labelledby="mesh-edge-title" className="rounded-lg border bg-surface">
      <header className="flex items-start gap-2 border-b px-4 py-3">
        <div className="min-w-0 flex-1">
          <p className="text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.edge.title')}</p>
          <h2 id="mesh-edge-title" className="break-all font-mono text-md font-semibold">
            {edge.identity}
          </h2>
          <div className="mt-1 flex flex-wrap items-center gap-1.5">
            <KindBadge kind={edge.kind} />
            <StatusBadge status={edge.status} />
            {edge.version && <Badge className="font-mono">{edge.version}</Badge>}
          </div>
        </div>
        <Button variant="ghost" size="icon-sm" aria-label={t('mesh.system.close')} onClick={() => onSelect(null)}>
          <X />
        </Button>
      </header>
      <div className="grid gap-4 p-4 text-sm">
        <p className="text-fg-muted">{t(`mesh.statusHelp.${edge.status}`)}</p>
        <div className="flex flex-wrap items-center gap-2">
          <SystemLink endpoint={edge.from} elements={elements} onSelect={onSelect} />
          <ArrowRight aria-label={t('mesh.edge.consumes')} className="size-4 text-fg-subtle" />
          {edge.to ? <SystemLink endpoint={edge.to} elements={elements} onSelect={onSelect} /> : <span className="font-mono">{targetText(edge)}</span>}
        </div>
        {edge.to && edge.target && (
          <p>
            <span className="text-fg-muted">{t('mesh.edge.target')}</span> <span className="font-mono">{targetText(edge)}</span>
          </p>
        )}
        {edge.status === 'ambiguous' && edge.candidates.length > 0 && (
          <div>
            <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.edge.candidates')}</h3>
            <ul aria-label={t('mesh.edge.candidates')} className={editable ? 'grid gap-1' : 'flex flex-wrap gap-x-3'}>
              {edge.candidates.map((candidate) => (
                <li key={`${candidate.system}@${candidate.version}`} className="flex items-center gap-2">
                  <SystemLink endpoint={candidate} elements={elements} onSelect={onSelect} />
                  {editable && <UseProvider edge={edge} candidate={candidate} selection={selection} elements={elements} />}
                </li>
              ))}
            </ul>
          </div>
        )}
        {edge.origins.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-fg-muted">{t('mesh.edge.origins')}</span>
            {edge.origins.map((origin) => (
              <Badge key={origin} tone={origin === 'extracted' ? 'neutral' : 'accent'}>
                {t(`mesh.origins.${origin}`)}
              </Badge>
            ))}
          </div>
        )}
        <div>
          <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.system.evidence')}</h3>
          {edge.evidence.length === 0 ? (
            <p className="text-fg-muted">{t('mesh.edge.noEvidence')}</p>
          ) : (
            <ul aria-label={t('mesh.system.evidence')} className="grid gap-1">
              {edge.evidence.map((ev, index) => (
                <li key={index} className="flex min-w-0">
                  <EvidenceText evidence={ev} />
                </li>
              ))}
            </ul>
          )}
        </div>
        {editable && consumer && <FixRelation edge={edge} selection={selection} consumer={consumer.label} projects={projects} />}
      </div>
    </section>
  )
}

/** Quick fixes written to the consumer's declarations: ignore the dependency, or name its provider. */
function FixRelation({ edge, selection, consumer, projects }: { edge: MeshEdge; selection: MeshWriteSelection; consumer: string; projects: ProjectOption[] }) {
  const { t } = useTranslation()
  const declare = useDeclare()
  const [ignoring, setIgnoring] = useState(false)
  const [choosing, setChoosing] = useState(false)
  const open = edge.status === 'unresolved' || edge.status === 'ambiguous'
  return (
    <div className="border-t pt-4">
      <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.fix.title')}</h3>
      <p className="mb-2 text-xs text-fg-muted">{t('mesh.fix.help', { system: consumer, file: DECLARATIONS_FILE })}</p>
      <div className="flex flex-wrap gap-2">
        {open && (
          <Button variant="secondary" size="sm" onClick={() => setChoosing(true)}>
            <Crosshair />
            {t('mesh.fix.choose')}
          </Button>
        )}
        <Button variant="secondary" size="sm" onClick={() => setIgnoring(true)}>
          <EyeOff />
          {t('mesh.fix.ignore')}
        </Button>
      </div>
      <ConfirmDialog
        open={ignoring}
        onOpenChange={setIgnoring}
        tone="primary"
        title={t('mesh.fix.ignoreTitle')}
        impact={t('mesh.fix.ignoreImpact', { identity: edge.identity, kind: t(`mesh.kinds.${edge.kind}`), system: consumer, file: DECLARATIONS_FILE })}
        confirmLabel={t('mesh.fix.ignoreConfirm')}
        pending={declare.pending}
        onConfirm={() => void declare.save(selection, { side: 'ignore', kind: edge.kind, identity: edge.identity }).then(() => setIgnoring(false))}
      />
      <DeclarationDialog
        open={choosing}
        onOpenChange={setChoosing}
        selection={selection}
        systemName={consumer}
        projects={projects}
        initial={{ side: 'consumes', kind: edge.kind, identity: edge.identity, target: edge.target ?? '' }}
      />
    </div>
  )
}

/** Makes one candidate of an ambiguous relation its provider. */
function UseProvider({ edge, candidate, selection, elements }: { edge: MeshEdge; candidate: MeshEndpoint; selection: MeshWriteSelection; elements: MeshElements }) {
  const { t } = useTranslation()
  const declare = useDeclare()
  const label = endpointLabel(elements, candidate, t('mesh.restricted'))
  if (candidate.system.startsWith('anon:')) return null
  return (
    <Button
      variant="ghost"
      size="sm"
      disabled={declare.pending}
      aria-label={t('mesh.fix.use', { system: label })}
      onClick={() => void declare.save(selection, { side: 'consumes', kind: edge.kind, identity: edge.identity, target: candidate.system })}
    >
      {t('mesh.fix.useShort')}
    </Button>
  )
}

function SystemLink({ endpoint, elements, onSelect }: { endpoint: MeshEndpoint; elements: MeshElements; onSelect: (selection: MeshSelection) => void }) {
  const { t } = useTranslation()
  const node = elements.resolve(endpoint)
  // Edges carry the version on each end; the panel always shows it.
  const label = endpointLabel(elements, endpoint, t('mesh.restricted'), true)
  if (!node) return <span>{label}</span>
  return (
    <Button variant="link" size="sm" className={node.anonymous ? 'italic text-fg-muted' : undefined} onClick={() => onSelect({ type: 'system', key: node.key })}>
      {label}
    </Button>
  )
}
