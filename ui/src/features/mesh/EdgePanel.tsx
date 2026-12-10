import { useTranslation } from 'react-i18next'
import { ArrowRight, X } from 'lucide-react'
import type { MeshEdge, MeshEndpoint } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { endpointLabel, targetText, type MeshElements } from './elements'
import type { MeshSelection } from './MeshGraph'
import { EvidenceText, KindBadge, StatusBadge } from './parts'

/** One relation: who consumes what from whom, its status and the consumer's evidence. */
export function EdgePanel({ edge, elements, onSelect }: { edge: MeshEdge; elements: MeshElements; onSelect: (selection: MeshSelection) => void }) {
  const { t } = useTranslation()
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
            <ul aria-label={t('mesh.edge.candidates')} className="flex flex-wrap gap-x-3">
              {edge.candidates.map((candidate) => (
                <li key={`${candidate.system}@${candidate.version}`}>
                  <SystemLink endpoint={candidate} elements={elements} onSelect={onSelect} />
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
      </div>
    </section>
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
