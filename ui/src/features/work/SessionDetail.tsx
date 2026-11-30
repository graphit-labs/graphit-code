import { Link, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Collapsible } from 'radix-ui'
import { ChevronRight, CornerDownRight, Flag, Lock, MoreHorizontal, PanelRightOpen } from 'lucide-react'
import { useSaveTask, useSessionRecord } from '@/api/queries'
import type { TaskStatus, TaskSummary } from '@/api/schemas'
import { Actor, StatusBadge } from '@/components/domain'
import { SectionTitle } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Sheet } from '@/components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Progress } from '@/components/ui/progress'
import { RelativeTime } from '@/components/ui/relative-time'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Tooltip } from '@/components/ui/tooltip'
import { useIsMobile } from '@/lib/use-media'
import { errorMessage } from '@/lib/errors'
import { useToast } from '@/components/ui/toast'
import { Activity } from './Activity'
import { NoteComposer } from './NoteComposer'
import { References } from './References'
import { StatusMenu } from './TaskControls'
import { TaskDetail, TaskDetailSkeleton } from './TaskDetail'

const ORDER: TaskStatus[] = ['in_progress', 'open', 'completed', 'cancelled']

/** A session: its plan, progress, tasks (with inline actions) and activity. */
export function SessionDetail({ id }: { id: string }) {
  const { t } = useTranslation()
  const session = useSessionRecord(id)
  const [params, setParams] = useSearchParams()
  const openTask = params.get('task')
  const mobile = useIsMobile()

  const setTask = (taskId: string | null) => {
    const next = new URLSearchParams(params)
    if (taskId) next.set('task', taskId)
    else next.delete('task')
    setParams(next)
  }

  if (session.isPending) return <TaskDetailSkeleton />
  if (session.isError) {
    return <ErrorState title={t('session.loadFailed')} message={errorMessage(session.error, t)} onRetry={() => void session.refetch()} retrying={session.isFetching} />
  }

  const record = session.data
  const live = record.tasks.filter((task) => task.status !== 'cancelled')
  const done = live.filter((task) => task.status === 'completed').length
  const openTitle = record.tasks.find((task) => task.id === openTask)?.title

  return (
    <article className="grid grid-cols-[minmax(0,1fr)] gap-6">
      <header className="grid gap-2">
        <div className="flex flex-wrap items-center gap-2 text-sm text-fg-muted">
          <StatusBadge status={record.status} />
          <Actor id={record.owner} />
          <span aria-hidden>·</span>
          <span>
            {t('task.updated')} <RelativeTime value={record.updated_at} />
          </span>
        </div>
        <h1 className="text-xl font-semibold leading-tight tracking-tight">{record.title}</h1>
        {record.description && <p className="max-w-prose text-fg-muted">{record.description}</p>}
      </header>

      <Card className="grid gap-3 p-4">
        <div className="flex items-baseline justify-between gap-3">
          <span className="font-medium">{t('session.progress')}</span>
          <span className="tabular text-sm text-fg-muted">{t('now.tasksDone', { done, total: live.length })}</span>
        </div>
        <Progress value={done} max={live.length} tone={done === live.length && live.length > 0 ? 'success' : 'accent'} label={t('now.progressLabel', { done, total: live.length })} />
        {record.progress ? (
          <div className="grid gap-1.5">
            <p>{record.progress.summary}</p>
            {record.progress.next_step && (
              <p className="flex gap-1.5 rounded-md bg-accent-soft px-3 py-2 text-sm text-accent-soft-fg">
                <CornerDownRight aria-hidden className="mt-0.5 size-3.5 shrink-0" />
                <span>
                  <span className="font-semibold">{t('now.next')}</span> {record.progress.next_step}
                </span>
              </p>
            )}
            <p className="text-xs text-fg-muted">
              <RelativeTime value={record.progress.at} />
            </p>
          </div>
        ) : (
          <p className="text-sm text-fg-muted">{t('session.noProgress')}</p>
        )}
      </Card>

      {record.strategy && (
        <Collapsible.Root>
          <Collapsible.Trigger className="group flex items-center gap-1.5 text-sm font-semibold uppercase tracking-wide text-fg-muted hover:text-fg">
            <ChevronRight aria-hidden className="size-4 transition-transform group-data-[state=open]:rotate-90" />
            {t('session.strategy')}
          </Collapsible.Trigger>
          <Collapsible.Content className="mt-2 max-w-prose whitespace-pre-wrap pl-5.5">{record.strategy}</Collapsible.Content>
        </Collapsible.Root>
      )}

      <section aria-labelledby="session-tasks">
        <SectionTitle id="session-tasks" count={record.tasks.length}>
          {t('session.tasks')}
        </SectionTitle>
        {record.tasks.length === 0 ? (
          <Card>
            <EmptyState compact title={t('session.noTasks.title')}>
              {t('session.noTasks.body')}
            </EmptyState>
          </Card>
        ) : (
          <Card>
            <ul className="divide-y">
              {[...record.tasks]
                .sort((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status) || a.priority - b.priority)
                .map((task) => (
                  <TaskRow key={task.id} task={task} onOpen={() => setTask(task.id)} />
                ))}
            </ul>
          </Card>
        )}
      </section>

      <References references={record.references} />

      <section className="grid gap-3" aria-labelledby="session-activity">
        <SectionTitle id="session-activity">{t('task.activity')}</SectionTitle>
        <NoteComposer id={record.id} target="session" />
        <Activity record={record} />
      </section>

      <Sheet open={!!openTask} onOpenChange={(open) => !open && setTask(null)} title={openTitle ?? t('task.title')} description={record.title} mobile={mobile}>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-8 pt-4 scrollbar-thin">
          {openTask && <TaskDetail id={openTask} inSheet />}
          {openTask && (
            <div className="mt-6 border-t pt-4">
              <Link to={`/work/tasks/${openTask}`} className="inline-flex items-center gap-1.5 text-sm font-medium text-accent hover:underline">
                <PanelRightOpen aria-hidden className="size-4" />
                {t('session.openFull')}
              </Link>
            </div>
          )}
        </div>
      </Sheet>
    </article>
  )
}

function TaskRow({ task, onOpen }: { task: TaskSummary; onOpen: () => void }) {
  const { t } = useTranslation()
  const save = useSaveTask()
  const toast = useToast()
  const blocked = !task.ready && task.status === 'open'
  const toggleFlag = () =>
    save.mutate(
      { id: task.id, flagged: !task.flagged },
      {
        onSuccess: () => toast({ title: task.flagged ? t('task.unflaggedToast') : t('task.flaggedToast'), description: task.title }),
        onError: (error) => toast({ tone: 'danger', title: t('task.flagFailed'), description: errorMessage(error, t) }),
      },
    )
  return (
    <li className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-2 px-3 py-2.5 sm:grid-cols-[auto_minmax(0,1fr)_auto] sm:px-4">
      <div className="col-span-2 row-start-2 sm:col-span-1 sm:row-start-1">
        <StatusMenu id={task.id} title={task.title} status={task.status} size="sm" />
      </div>
      <button type="button" onClick={onOpen} className="min-w-0 text-left hover:underline focus-visible:underline">
        <span className={task.status === 'cancelled' ? 'text-fg-muted line-through' : 'font-medium'}>{task.title}</span>
        <span className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-fg-muted">
          {task.flagged && (
            <span className="inline-flex items-center gap-1 text-warning">
              <Flag aria-hidden className="size-3.5 fill-current" />
              {t('task.flagged')}
            </span>
          )}
          {blocked && (
            <span className="inline-flex items-center gap-1 text-danger">
              <Lock aria-hidden className="size-3.5" />
              {t('task.blocked')}
            </span>
          )}
          {task.owner && <Actor id={task.owner} />}
        </span>
      </button>
      <DropdownMenu>
        <Tooltip content={t('task.actions')}>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost" size="icon-sm" aria-label={t('task.actionsFor', { title: task.title })}>
              <MoreHorizontal />
            </Button>
          </DropdownMenuTrigger>
        </Tooltip>
        <DropdownMenuContent>
          <DropdownMenuItem onSelect={onOpen}>{t('task.openAndNote')}</DropdownMenuItem>
          <DropdownMenuItem onSelect={toggleFlag}>
            <Flag />
            {task.flagged ? t('task.unflag') : t('task.flag')}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </li>
  )
}
