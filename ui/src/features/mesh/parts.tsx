import { useTranslation } from 'react-i18next'
import type { EdgeStatus, MeshEvidence, MeshFileEvidence, MeshKind, MeshOrigin } from '@/api/mesh'
import { Badge, type BadgeProps } from '@/components/ui/badge'
import { cn } from '@/lib/utils'

const SWATCH: Record<MeshKind, string> = {
  http: 'bg-mesh-http',
  grpc: 'bg-mesh-grpc',
  graphql: 'bg-mesh-graphql',
  topic: 'bg-mesh-topic',
  package: 'bg-mesh-package',
  database: 'bg-mesh-database',
  resource: 'bg-mesh-resource',
}

const STROKE: Record<MeshKind, string> = {
  http: 'stroke-mesh-http',
  grpc: 'stroke-mesh-grpc',
  graphql: 'stroke-mesh-graphql',
  topic: 'stroke-mesh-topic',
  package: 'stroke-mesh-package',
  database: 'stroke-mesh-database',
  resource: 'stroke-mesh-resource',
}

const TONE: Record<EdgeStatus, NonNullable<BadgeProps['tone']>> = {
  resolved: 'success',
  external: 'outline',
  drift: 'warning',
  unresolved: 'danger',
}

export function KindSwatch({ kind, className }: { kind: MeshKind; className?: string }) {
  return <span aria-hidden className={cn('inline-block size-2.5 shrink-0 rounded-full', SWATCH[kind], className)} />
}

export function KindBadge({ kind }: { kind: MeshKind }) {
  const { t } = useTranslation()
  return (
    <Badge tone="outline">
      <KindSwatch kind={kind} className="size-2" />
      {t(`mesh.kinds.${kind}`)}
    </Badge>
  )
}

export function StatusBadge({ status }: { status: EdgeStatus }) {
  const { t } = useTranslation()
  return <Badge tone={TONE[status]}>{t(`mesh.statuses.${status}`)}</Badge>
}

/** A short line drawn the way the graph draws an edge of this status. */
export function EdgeSample({ status, kind = 'http' }: { status: EdgeStatus; kind?: MeshKind }) {
  const dash = status === 'external' || status === 'unresolved' ? '5 3' : undefined
  return (
    <svg aria-hidden viewBox="0 0 32 8" className="h-2 w-8 shrink-0">
      <line
        x1="1"
        y1="4"
        x2="31"
        y2="4"
        strokeWidth={status === 'drift' ? 2.6 : 1.8}
        strokeDasharray={dash}
        strokeLinecap="round"
        className={status === 'drift' ? 'stroke-warning' : STROKE[kind]}
        opacity={status === 'unresolved' ? 0.75 : 1}
      />
    </svg>
  )
}

/** Where in the code: `path:line`, or the path alone when the evidence names no line. */
export function EvidenceText({ evidence }: { evidence: MeshEvidence | MeshFileEvidence }) {
  const line = 'start_line' in evidence ? evidence.start_line : evidence.line
  return (
    <span className="truncate font-mono text-xs text-fg-muted" title={evidence.path}>
      {line ? `${evidence.path}:${line}` : evidence.path}
    </span>
  )
}

/** Who recorded an entry: an agent while working, or a person. */
export function OriginBadge({ origin }: { origin: MeshOrigin }) {
  const { t } = useTranslation()
  return <Badge tone={origin === 'person' ? 'accent' : 'neutral'}>{t(`mesh.origins.${origin}`)}</Badge>
}
