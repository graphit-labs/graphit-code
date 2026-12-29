import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Cpu, Database, Moon, Plug, RefreshCw, Server } from 'lucide-react'
import { useDaemonStatus, useDreamStatus, useFeature, useIndexStatus, useRunIndex, useStatus } from '@/api/queries'
import type { EmbeddingStatus, IndexStatus, ModelDownload, ModelSlot, Project } from '@/api/schemas'
import { useProjectState } from '@/app/project'
import { Page, PageHeader } from '@/components/page'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Badge, StatusDot } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { CopyButton } from '@/components/ui/copy-button'
import { Progress } from '@/components/ui/progress'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'

type Tone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger' | 'info'

const PHASES = ['ast.source_graph', 'ast.lexical', 'ast.embeddings', 'knowledge.documents_lexical', 'knowledge.embeddings'] as const
const PHASE_TONE: Record<string, Tone> = {
  completed: 'success',
  running: 'accent',
  pending: 'accent',
  failed: 'danger',
  models_unavailable: 'warning',
  no_corpus: 'neutral',
  unobserved: 'neutral',
}

const MCP_SNIPPET = JSON.stringify({ mcpServers: { graphit: { command: 'graphit', args: ['mcp'] } } }, null, 2)

/** Status: is Graphit healthy, are projects indexed, are the models working, and how to connect an agent. */
export function StatusPage() {
  const { t } = useTranslation()
  const full = useFeature('status')
  const dream = useFeature('dream')
  return (
    <Page>
      <PageHeader title={t('health.title')} description={t('health.description')} />
      <div className="grid grid-cols-[minmax(0,1fr)] gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1fr)] lg:items-start">
        <div className="grid min-w-0 gap-6">
          <DaemonCard full={full} />
          {full && <IndexCard />}
        </div>
        <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-6">
          {full && <ModelsCard />}
          {dream && <DreamCard />}
          <ConnectCard />
        </div>
      </div>
    </Page>
  )
}

function Panel({ id, icon, title, action, children }: { id: string; icon: ReactNode; title: ReactNode; action?: ReactNode; children: ReactNode }) {
  return (
    <section aria-labelledby={id} className="min-w-0 rounded-lg border bg-surface shadow-sm">
        <header className="flex items-center gap-2 border-b px-4 py-3">
          <span aria-hidden className="text-fg-muted [&_svg]:size-4">
            {icon}
          </span>
          <h2 id={id} className="min-w-0 flex-1 text-md font-semibold">
            {title}
          </h2>
          {action}
        </header>
      <div className="p-4">{children}</div>
    </section>
  )
}

function Facts({ items }: { items: Array<[ReactNode, ReactNode]> }) {
  return (
    <dl className="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] gap-x-6 gap-y-2 text-base">
      {items.map(([label, value], i) => (
        <div key={i} className="contents">
          <dt className="text-fg-muted">{label}</dt>
          <dd className="min-w-0 break-words">{value}</dd>
        </div>
      ))}
    </dl>
  )
}

function DaemonCard({ full }: { full: boolean }) {
  const { t } = useTranslation()
  const status = useStatus()
  const daemon = useDaemonStatus()
  const data = full ? status.data?.daemon : daemon.data
  const query = full ? status : daemon
  return (
    <Panel id="status-daemon" icon={<Server />} title={t('health.daemon.title')}>
      {query.isPending ? (
        <SkeletonList rows={3} label={t('common.loading')} />
      ) : query.isError ? (
        <ErrorState compact title={t('health.daemon.down')} message={errorMessage(query.error, t)} onRetry={() => void query.refetch()} retrying={query.isFetching} />
      ) : (
        <Facts
          items={[
            [
              t('health.daemon.state'),
              <span key="state" className="inline-flex items-center gap-2">
                <StatusDot tone={data?.state === 'running' ? 'success' : 'warning'} pulse={data?.state === 'running'} />
                {t(`health.daemon.states.${data?.state ?? 'running'}`)}
              </span>,
            ],
            ...(status.data && full ? ([[t('health.daemon.version'), <span key="v" className="font-mono">{status.data.daemon.version}</span>]] as Array<[ReactNode, ReactNode]>) : []),
            [t('health.daemon.pid'), <span key="pid" className="font-mono tabular">{data?.pid}</span>],
          ]}
        />
      )}
    </Panel>
  )
}

function IndexCard() {
  const { t } = useTranslation()
  const { projects, project: current } = useProjectState()
  const local = projects.filter((p) => p.dir)
  return (
    <Panel id="status-index" icon={<Database />} title={t('health.index.title')}>
      {local.length === 0 ? (
        <ProjectGate compact>
          <p className="text-sm text-fg-muted">{t('health.index.none')}</p>
        </ProjectGate>
      ) : (
        <ul className="grid grid-cols-[minmax(0,1fr)] gap-4">
          {[...local].sort((a, b) => Number(b.id === current?.id) - Number(a.id === current?.id)).map((project) => (
            <li key={`${project.id}@${project.version}`}>
              <ProjectIndex project={project} />
            </li>
          ))}
        </ul>
      )}
    </Panel>
  )
}

function ProjectIndex({ project }: { project: Project }) {
  const { t } = useTranslation()
  const status = useIndexStatus(project)
  const run = useRunIndex()
  const toast = useToast()
  const running = status.data?.observation.running || run.isPending
  const rescan = () =>
    run.mutate(project, {
      onSuccess: () => toast({ tone: 'success', title: t('health.index.requested'), description: project.name }),
      onError: (error) => toast({ tone: 'danger', title: t('health.index.failed'), description: errorMessage(error, t) }),
    })
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-2 rounded-lg border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-0 flex-1 basis-48">
          <span className="block truncate font-medium">{project.name}</span>
          <span className="block truncate font-mono text-xs text-fg-muted" title={project.dir ?? undefined}>
            {project.dir} {project.version && `· ${project.version}`}
          </span>
        </span>
        {status.data && <Badge tone={PHASE_TONE[status.data.state] ?? 'neutral'}>{t(`health.index.state.${status.data.state}`)}</Badge>}
        <Button size="sm" variant="secondary" onClick={rescan} disabled={running || status.data?.supervisor_available === false}>
          <RefreshCw className={cn(running && 'motion-safe:animate-spin')} />
          {t('health.index.rescan')}
        </Button>
      </div>
      {status.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} />
      ) : status.isError ? (
        <ErrorState compact message={errorMessage(status.error, t)} onRetry={() => void status.refetch()} retrying={status.isFetching} />
      ) : (
        <>
          <Phases status={status.data} />
          {status.data.embeddings && <Embeddings status={status.data.embeddings} />}
        </>
      )}
    </div>
  )
}

const COVERAGE_TONE: Record<string, Tone> = { complete: 'success', partial: 'accent', none: 'warning' }

/** The installation's embedding space and how much of each module has vectors in it. */
function Embeddings({ status }: { status: EmbeddingStatus }) {
  const { t } = useTranslation()
  if (!status.space) return null
  const modules = Object.entries(status.modules).sort(([a], [b]) => a.localeCompare(b))
  return (
    <div className="grid gap-1.5 border-t pt-2 text-sm">
      <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span className="min-w-0 flex-1">{t('health.index.embeddings.title')}</span>
        <Badge tone={status.state === 'reembedding' ? 'accent' : 'success'}>{t(`health.index.embeddings.state.${status.state}`)}</Badge>
      </span>
      <span className="truncate font-mono text-xs text-fg-muted" title={status.space.space_id}>
        {status.space.model} · {status.space.dimensions}d · {status.space.space_id.slice(0, 12)}
      </span>
      <ul className="grid gap-1">
        {modules.map(([name, coverage]) => (
          <li key={name} className="flex flex-wrap items-center gap-x-2">
            <StatusDot tone={COVERAGE_TONE[coverage.state] ?? 'neutral'} pulse={coverage.state === 'partial'} />
            <span className="min-w-0 flex-1">{t(`health.index.embeddings.module.${name}`, { defaultValue: name })}</span>
            <span className="text-fg-muted">
              {'embedded' in coverage
                ? t('health.index.embeddings.count', { embedded: coverage.embedded, total: coverage.total })
                : t(`health.index.state.${coverage.state}`)}
            </span>
          </li>
        ))}
      </ul>
    </div>
  )
}

function Phases({ status }: { status: IndexStatus }) {
  const { t } = useTranslation()
  return (
    <ul className="grid gap-1.5 text-sm">
      {PHASES.filter((name) => status.observation.phases[name]).map((name) => {
        const phase = status.observation.phases[name]!
        return (
          <li key={name} className="grid gap-0.5">
            <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <StatusDot tone={PHASE_TONE[phase.state] ?? 'neutral'} pulse={phase.state === 'running'} />
              <span className="min-w-0 flex-1">{t(`health.index.phase.${name}`)}</span>
              <span className="text-fg-muted">{t(`health.index.state.${phase.state}`, { defaultValue: phase.state.replaceAll('_', ' ') })}</span>
              {phase.last_completed_at ? <RelativeTime value={phase.last_completed_at} className="text-fg-subtle" /> : null}
            </span>
            {phase.last_error && <span className="break-words pl-4 text-danger">{phase.last_error}</span>}
          </li>
        )
      })}
      {status.observation.last_batch_error && <li className="break-words text-danger">{status.observation.last_batch_error}</li>}
    </ul>
  )
}

function ModelsCard() {
  const { t } = useTranslation()
  const status = useStatus()
  const models = status.data?.models
  const download = models?.download && models.download.state !== 'ready' ? models.download : null
  return (
    <Panel id="status-models" icon={<Cpu />} title={t('health.models.title')}>
      {status.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} />
      ) : status.isError ? (
        <ErrorState compact message={errorMessage(status.error, t)} onRetry={() => void status.refetch()} retrying={status.isFetching} />
      ) : (
        <div className="grid gap-3">
          {download && <Download download={download} />}
          {!models?.configured || models.slots.length === 0 ? (
            !download && <p className="text-sm">{t('health.models.none')}</p>
          ) : (
            <ul className="grid gap-3">
              {models.slots.map((slot) => (
                <li key={slot.slot}>
                  <ModelRow slot={slot} />
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </Panel>
  )
}

const DOWNLOAD_TONE: Record<ModelDownload['state'], Tone> = { downloading: 'accent', ready: 'success', failed: 'danger', disabled: 'warning' }

/** The local provider's models downloading by themselves; search uses text matching meanwhile. */
function Download({ download }: { download: ModelDownload }) {
  const { t, i18n } = useTranslation()
  const size = (bytes: number) => new Intl.NumberFormat(i18n.language, { style: 'unit', unit: 'megabyte', maximumFractionDigits: 0 }).format(bytes / 1e6)
  return (
    <div className="grid gap-2 rounded-lg border p-3 text-sm" aria-live="polite">
      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-0 flex-1 font-medium">{t('health.models.download.title')}</span>
        <Badge tone={DOWNLOAD_TONE[download.state]}>{t(`health.models.download.state.${download.state}`)}</Badge>
      </div>
      {download.state === 'disabled' ? (
        <>
          <p className="text-fg-muted">{t('health.models.download.disabled')}</p>
          {download.models
            .filter((model) => model.state !== 'present')
            .map((model) => (
              <Command key={model.model} value={`graphit models install ${model.model}`} />
            ))}
        </>
      ) : (
        <>
          <Progress
            value={download.received_bytes}
            max={download.total_bytes}
            label={t('health.models.download.progress', { received: size(download.received_bytes), total: size(download.total_bytes) })}
          />
          <ul className="grid gap-1">
            {download.models.map((model) => (
              <li key={model.model} className="flex flex-wrap items-center gap-x-2">
                <StatusDot tone={model.state === 'present' ? 'success' : model.state === 'failed' ? 'danger' : 'accent'} pulse={model.state === 'downloading'} />
                <span className="min-w-0 flex-1">{t(`health.models.task.${model.task}`)}</span>
                <span className="text-fg-muted tabular">
                  {model.state === 'downloading'
                    ? t('health.models.download.progress', { received: size(model.received_bytes), total: size(model.total_bytes) })
                    : t(`health.models.download.model.${model.state}`)}
                </span>
              </li>
            ))}
          </ul>
          {download.error && (
            <p className="break-words text-danger">
              {t('health.models.download.error', { message: download.error.message })}
              {download.retry_in_seconds !== undefined && ` ${t('health.models.download.retry', { count: download.retry_in_seconds })}`}
            </p>
          )}
          <p className="text-fg-muted">{t('health.models.download.meanwhile')}</p>
        </>
      )}
    </div>
  )
}

function ModelRow({ slot }: { slot: ModelSlot }) {
  const { t } = useTranslation()
  const seen = slot.observation
  const tone: Tone = !seen ? 'neutral' : seen.error ? 'danger' : 'success'
  return (
    <div className="grid gap-1 rounded-lg border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-0 flex-1">
          <span className="block font-medium">{t(`health.models.task.${slot.task}`)}</span>
          <span className="block truncate font-mono text-xs text-fg-muted">
            {slot.model} · {slot.revision}
          </span>
        </span>
        <Badge tone={tone}>{!seen ? t('health.models.idle') : seen.error ? t('health.models.failing') : t('health.models.working')}</Badge>
      </div>
      {seen && (
        <p className="text-sm text-fg-muted">
          {seen.error
            ? t('health.models.lastError', { error: seen.error })
            : t('health.models.device', { device: seen.device ? `${seen.device.provider}${seen.device.provider === 'CPU' ? '' : ` #${seen.device.device_id}`}` : '—' })}{' '}
          · <RelativeTime value={seen.at} />
        </p>
      )}
      {!seen && <p className="text-sm text-fg-muted">{t('health.models.idleHint')}</p>}
    </div>
  )
}

function DreamCard() {
  const { t } = useTranslation()
  const dream = useDreamStatus()
  return (
    <Panel id="status-dream" icon={<Moon />} title={t('health.dream.title')}>
      {dream.isPending ? (
        <ProjectGate compact>
          <SkeletonList rows={2} label={t('common.loading')} />
        </ProjectGate>
      ) : dream.isError ? (
        <ErrorState compact message={errorMessage(dream.error, t)} onRetry={() => void dream.refetch()} retrying={dream.isFetching} />
      ) : (
        <div className="grid gap-3">
          <p className="text-sm text-fg-muted">{t('health.dream.about')}</p>
          <Facts
            items={[
              [t('health.dream.enabled'), dream.data.enabled ? t('health.dream.on') : t('health.dream.off')],
              [t('health.dream.worker'), dream.data.worker_attached ? t('health.dream.attached') : t('health.dream.detached')],
              [t('health.dream.idle'), t('health.dream.minutes', { count: Math.round(dream.data.idle_timeout_seconds / 60) })],
              [t('health.dream.max'), t('health.dream.minutes', { count: Math.round(dream.data.max_duration_seconds / 60) })],
            ]}
          />
          {!dream.data.enabled && <Command value="graphit config set dream.enabled true" />}
        </div>
      )}
    </Panel>
  )
}

function ConnectCard() {
  const { t } = useTranslation()
  return (
    <Panel id="status-connect" icon={<Plug />} title={t('health.connect.title')}>
      <div className="grid gap-3 text-sm">
        <p>{t('health.connect.sync')}</p>
        <Command value="graphit sync" />
        <p>{t('health.connect.manual')}</p>
        <div className="relative">
          <pre className="overflow-x-auto rounded-md border bg-code-bg p-3 pr-11 font-mono text-xs scrollbar-thin">{MCP_SNIPPET}</pre>
          <CopyButton value={MCP_SNIPPET} label={t('health.connect.copy')} className="absolute right-1.5 top-1.5" />
        </div>
      </div>
    </Panel>
  )
}

function Command({ value }: { value: string }) {
  const { t } = useTranslation()
  return (
    <div className="flex min-w-0 items-center gap-1 rounded-md border bg-code-bg py-1 pl-3 pr-1">
      <code className="min-w-0 flex-1 truncate font-mono text-xs">{value}</code>
      <CopyButton value={value} label={t('health.copyCommand')} />
    </div>
  )
}
