import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowRight, Crosshair, Trash2, X } from 'lucide-react'
import { MESH_FILE, type MeshEdge, type MeshEndpoint, type MeshScope, type MeshWriteSelection } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { RetargetDialog } from './dialogs'
import { useMeshEdit } from './editing'
import { endpointLabel, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'
import { EvidenceText, KindBadge, OriginBadge, StatusBadge } from './parts'

/**
 * One relation: who consumes what from whom, its status, its note and the consumer's evidence.
 * In the local scope, a drifting or unresolved relation of a local project can be pointed at
 * another system or removed from its mesh file.
 */
export function EdgePanel({ edge, elements, onSelect, scope = 'broker' }: { edge: MeshEdge; elements: MeshElements; onSelect: (selection: MeshSelection) => void; scope?: MeshScope }) {
  const { t } = useTranslation()
  const consumer = elements.resolve(edge.from)
  const editable = scope === 'local' && consumer?.type === 'project' && !consumer.anonymous && !consumer.unmapped && (edge.status === 'drift' || edge.status === 'unresolved')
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
          {edge.to ? <SystemLink endpoint={edge.to} elements={elements} onSelect={onSelect} /> : <span className="italic text-fg-muted">{t('mesh.edge.noTarget')}</span>}
        </div>
        {edge.note && (
          <div>
            <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.edge.note')}</h3>
            <p>{edge.note}</p>
          </div>
        )}
        {edge.origins.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-fg-muted">{t('mesh.edge.origins')}</span>
            {edge.origins.map((origin) => (
              <OriginBadge key={origin} origin={origin} />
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
        {editable && consumer && <FixRelation edge={edge} selection={selection} consumer={consumer.label} onDone={() => onSelect({ type: 'system', key: consumer.key })} />}
      </div>
    </section>
  )
}

/** Fixes written to the consumer's mesh file: point the dependency at another system, or remove it. */
function FixRelation({ edge, selection, consumer, onDone }: { edge: MeshEdge; selection: MeshWriteSelection; consumer: string; onDone: () => void }) {
  const { t } = useTranslation()
  const edit = useMeshEdit()
  const [retargeting, setRetargeting] = useState(false)
  const [removing, setRemoving] = useState(false)
  return (
    <div className="border-t pt-4">
      <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.fix.title')}</h3>
      <p className="mb-2 text-xs text-fg-muted">{t('mesh.fix.help', { system: consumer, file: MESH_FILE })}</p>
      <div className="flex flex-wrap gap-2">
        <Button variant="secondary" size="sm" onClick={() => setRetargeting(true)}>
          <Crosshair />
          {t('mesh.fix.retarget')}
        </Button>
        <Button variant="danger-ghost" size="sm" onClick={() => setRemoving(true)}>
          <Trash2 />
          {t('mesh.fix.remove')}
        </Button>
      </div>
      <ConfirmDialog
        open={removing}
        onOpenChange={setRemoving}
        title={t('mesh.fix.removeTitle')}
        impact={t('mesh.fix.removeImpact', { identity: edge.identity, kind: t(`mesh.kinds.${edge.kind}`), system: consumer, file: MESH_FILE })}
        confirmLabel={t('mesh.fix.removeConfirm')}
        pending={edit.pending}
        onConfirm={() =>
          void edit.remove(selection, { side: 'consumes', kind: edge.kind, identity: edge.identity, ...(edge.to ? { target: edge.to.system } : {}) }).then((outcome) => {
            setRemoving(false)
            if (outcome.ok) onDone()
          })
        }
      />
      <RetargetDialog open={retargeting} onOpenChange={setRetargeting} edge={edge} selection={selection} systemName={consumer} onRetargeted={onDone} />
    </div>
  )
}

function SystemLink({ endpoint, elements, onSelect }: { endpoint: MeshEndpoint; elements: MeshElements; onSelect: (selection: MeshSelection) => void }) {
  const { t } = useTranslation()
  const node = elements.resolve(endpoint)
  // Edges carry the version on each end; the panel always shows it.
  const label = endpointLabel(elements, endpoint, t('mesh.restricted'), true)
  if (!node) return <span>{label}</span>
  return (
    <Button variant="link" size="sm" className={node.anonymous || node.unmapped ? 'italic text-fg-muted' : undefined} onClick={() => onSelect({ type: 'system', key: node.key })}>
      {label}
    </Button>
  )
}
