import type { ReactNode } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { CalendarClock, CheckCircle2, CircleDot, CornerDownRight, Lock } from 'lucide-react'
import { useSessionRecord, useTaskRecord } from '@/api/queries'
import type { TaskRecord } from '@/api/schemas'
import { Actor, BlockedBadge, StatusIcon } from '@/components/domain'
import { CopyButton } from '@/components/ui/copy-button'
import { RelativeTime } from '@/components/ui/relative-time'
import { Skeleton, SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { SectionTitle } from '@/components/page'
import { errorMessage } from '@/lib/errors'
import { Activity } from './Activity'
import { NoteComposer } from './NoteComposer'
import { References } from './References'
import { FlagToggle, StatusMenu } from './TaskControls'

/** Everything about one task, with the human actions: status, flag, note. */
export function TaskDetail({ id, inSheet = false }: { id: string; inSheet?: boolean }) {
  const { t } = useTranslation()
  const task = useTaskRecord(id)

  if (task.isPending) return <TaskDetailSkeleton />
  if (task.isError) return <ErrorState title={t('task.loadFailed')} message={errorMessage(task.error, t)} onRetry={() => void task.refetch()} retrying={task.isFetching} />

  const record = task.data
  return (
    <article className="grid grid-cols-[minmax(0,1fr)] gap-6">
      <header className="grid gap-3">
        {/* In a sheet, the sheet's own title names the task. */}
        {!inSheet && <h1 className="text-lg font-semibold leading-snug">{record.title}</h1>}
        <div className="flex flex-wrap items-center gap-2">
          <StatusMenu id={record.id} title={record.title} status={record.status} />
          <FlagToggle id={record.id} title={record.title} flagged={record.flagged} />
          {!record.ready && record.status === 'open' && <BlockedBadge />}
        </div>
      </header>

      <dl className="grid grid-cols-2 gap-x-6 gap-y-3 text-sm sm:grid-cols-3">
        <Fact label={t('task.owner')}>
          <Actor id={record.owner} />
        </Fact>
        <Fact label={t('task.priority')}>
          <span className="tabular">{t('task.priorityValue', { value: record.priority })}</span>
        </Fact>
        <Fact label={t('task.type')}>{t(`task.types.${record.task_type}`, { defaultValue: record.task_type })}</Fact>
        <Fact label={t('task.updated')}>
          <RelativeTime value={record.updated_at} />
        </Fact>
        {record.schedule?.due_date && (
          <Fact label={t('task.due')}>
            <span className="inline-flex items-center gap-1">
              <CalendarClock aria-hidden className="size-3.5 text-fg-muted" />
              {new Date(`${record.schedule.due_date}T00:00:00`).toLocaleDateString()}
            </span>
          </Fact>
        )}
        {record.session_id && <SessionFact id={record.session_id} />}
        {record.commit && (
          <Fact label={t('task.commit')}>
            <span className="inline-flex items-center gap-1 font-mono text-xs">
              {record.commit.slice(0, 10)}
              <CopyButton value={record.commit} label={t('task.copyCommit')} />
            </span>
          </Fact>
        )}
      </dl>

      {record.progress && (
        <div className="grid gap-2 rounded-lg bg-surface-2 p-3">
          <p>{record.progress.summary}</p>
          {record.progress.next_step && (
            <p className="flex gap-1.5 text-sm">
              <CornerDownRight aria-hidden className="mt-0.5 size-3.5 shrink-0 text-accent" />
              <span>
                <span className="font-medium">{t('now.next')}</span> {record.progress.next_step}
              </span>
            </p>
          )}
          <p className="text-xs text-fg-muted">
            <RelativeTime value={record.progress.at} />
          </p>
        </div>
      )}

      {record.description && (
        <section>
          <SectionTitle>{t('task.description')}</SectionTitle>
          <p className="whitespace-pre-wrap">{record.description}</p>
        </section>
      )}

      {record.acceptance.length > 0 && (
        <section>
          <SectionTitle>{t('task.acceptance')}</SectionTitle>
          <ul className="grid gap-1.5">
            {record.acceptance.map((item) => (
              <li key={item} className="flex gap-2">
                <CheckCircle2 aria-hidden className={record.status === 'completed' ? 'mt-0.5 size-4 shrink-0 text-success' : 'mt-0.5 size-4 shrink-0 text-fg-subtle'} />
                <span>{item}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {record.depends_on.length > 0 && <Dependencies record={record} />}

      <References references={record.references} />

      <section className="grid gap-3">
        <SectionTitle>{t('task.activity')}</SectionTitle>
        <NoteComposer id={record.id} target="task" />
        <Activity record={record} />
      </section>
    </article>
  )
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-xs font-medium text-fg-muted">{label}</dt>
      <dd className="mt-0.5 truncate">{children}</dd>
    </div>
  )
}

function SessionFact({ id }: { id: string }) {
  const { t } = useTranslation()
  const session = useSessionRecord(id)
  return (
    <Fact label={t('task.session')}>
      {session.data ? (
        <Link to={`/work/sessions/${id}`} className="text-accent hover:underline">
          {session.data.title}
        </Link>
      ) : (
        <Skeleton className="h-4 w-32" />
      )}
    </Fact>
  )
}

function Dependencies({ record }: { record: TaskRecord }) {
  const { t } = useTranslation()
  return (
    <section>
      <SectionTitle>{t('task.dependsOn')}</SectionTitle>
      <ul className="grid gap-1">
        {record.depends_on.map((dep) => (
          <Dependency key={dep} id={dep} />
        ))}
      </ul>
      {!record.ready && (
        <p className="mt-2 flex items-center gap-1.5 text-sm text-fg-muted">
          <Lock aria-hidden className="size-3.5" />
          {t('task.blockedHint')}
        </p>
      )}
    </section>
  )
}

function Dependency({ id }: { id: string }) {
  const dep = useTaskRecord(id)
  return (
    <li>
      <Link to={`/work/tasks/${id}`} className="flex items-center gap-2 rounded-md px-1 py-1 hover:bg-surface-2">
        {dep.data ? <StatusIcon status={dep.data.status} /> : <CircleDot aria-hidden className="size-4 text-fg-subtle" />}
        <span className="truncate">{dep.data?.title ?? <Skeleton className="h-4 w-40" />}</span>
      </Link>
    </li>
  )
}

export function TaskDetailSkeleton() {
  const { t } = useTranslation()
  return (
    <div className="grid gap-6">
      <div className="grid gap-3">
        <Skeleton className="h-6 w-3/4" />
        <div className="flex gap-2">
          <Skeleton className="h-8 w-28" />
          <Skeleton className="h-8 w-20" />
        </div>
      </div>
      <SkeletonList rows={4} label={t('common.loading')} />
    </div>
  )
}
