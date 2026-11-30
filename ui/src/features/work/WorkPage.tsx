import { useDeferredValue, useState } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Flag, ListChecks, Lock, MousePointerClick, Search, X } from 'lucide-react'
import { useCatalogue, type CatalogueInput } from '@/api/queries'
import type { TaskStatus } from '@/api/schemas'
import { StatusIcon } from '@/components/domain'
import { BackLink } from '@/components/page'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Progress } from '@/components/ui/progress'
import { RelativeTime } from '@/components/ui/relative-time'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { useIsDesktop } from '@/lib/use-media'
import { cn } from '@/lib/utils'
import { SessionDetail } from './SessionDetail'
import { TaskDetail } from './TaskDetail'

type View = 'sessions' | 'tasks'
type Filter = 'active' | 'open' | 'done' | 'all'

const FILTER_STATUS: Record<Filter, TaskStatus | undefined> = {
  active: 'in_progress',
  open: 'open',
  done: 'completed',
  all: undefined,
}

/**
 * Work: sessions and tasks in one area. List and detail sit side by side on wide screens;
 * on narrow screens the detail is its own route with a back control.
 */
export function WorkPage() {
  const { t } = useTranslation()
  const { sessionId, taskId } = useParams()
  const desktop = useIsDesktop()
  const [params] = useSearchParams()
  const selected = sessionId ?? taskId
  const view: View = (params.get('view') as View | null) ?? (taskId ? 'tasks' : 'sessions')
  const backTo = `/work${view === 'tasks' ? '?view=tasks' : ''}`

  if (!desktop && selected) {
    return (
      <div className="mx-auto w-full max-w-3xl px-4 pb-10 pt-3">
        <BackLink to={backTo} className="mb-3">
          {t('work.back')}
        </BackLink>
        {sessionId ? <SessionDetail id={sessionId} /> : <TaskDetail id={taskId!} />}
      </div>
    )
  }

  return (
    <div className="flex h-full min-h-0">
      <WorkList view={view} selected={selected} className={cn(desktop ? 'w-[24rem] shrink-0 border-r xl:w-[26rem]' : 'flex-1')} />
      {desktop && (
        <div className="relative min-w-0 flex-1 overflow-y-auto scrollbar-thin">
          <div className="mx-auto w-full max-w-4xl px-6 pb-10 pt-5">
            {sessionId ? (
              <SessionDetail id={sessionId} />
            ) : taskId ? (
              <TaskDetail id={taskId} />
            ) : (
              <EmptyState icon={<MousePointerClick />} title={t('work.pick.title')} className="mt-16">
                {t('work.pick.body')}
              </EmptyState>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

function WorkList({ view, selected, className }: { view: View; selected?: string; className?: string }) {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const [text, setText] = useState('')
  const deferred = useDeferredValue(text.trim())
  const requested = (params.get('filter') as Filter | null) ?? 'active'
  // Sessions have no "open" state worth listing on its own.
  const filter: Filter = view === 'sessions' && requested === 'open' ? 'active' : requested
  const flaggedOnly = params.get('flagged') === '1'

  const setParam = (key: string, value: string | null) => {
    const next = new URLSearchParams(params)
    if (value === null) next.delete(key)
    else next.set(key, value)
    setParams(next, { replace: true })
  }

  const input: CatalogueInput =
    view === 'sessions'
      ? { kind: 'session', text: deferred || undefined, status: FILTER_STATUS[filter], limit: 50 }
      : { kind: 'task', text: deferred || undefined, status: FILTER_STATUS[filter], flagged: flaggedOnly || undefined, limit: 50 }
  const list = useCatalogue(input)
  const items = list.data?.items ?? []
  const query = params.toString() ? `?${params.toString()}` : ''

  return (
    <section aria-labelledby="work-title" className={cn('flex min-h-0 flex-col bg-surface', className)}>
      <div className="grid gap-3 border-b px-4 pb-3 pt-5">
        <div className="flex items-center justify-between gap-3">
          <h1 id="work-title" className="text-xl font-semibold tracking-tight">
            {t('work.title')}
          </h1>
          <Segmented aria-label={t('work.view')} value={view} onValueChange={(v) => setParam('view', v === 'sessions' ? null : v)}>
            <SegmentedItem value="sessions">{t('work.sessions')}</SegmentedItem>
            <SegmentedItem value="tasks">{t('work.tasks')}</SegmentedItem>
          </Segmented>
        </div>
        <div className="relative">
          <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
          <Input
            type="search"
            value={text}
            onChange={(e) => setText(e.target.value)}
            placeholder={view === 'sessions' ? t('work.searchSessions') : t('work.searchTasks')}
            aria-label={view === 'sessions' ? t('work.searchSessions') : t('work.searchTasks')}
            className="pl-8"
          />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Segmented aria-label={t('work.filter')} value={filter} onValueChange={(v) => setParam('filter', v === 'active' ? null : v)}>
            {(['active', 'open', 'done', 'all'] as Filter[])
              .filter((f) => view === 'tasks' || f !== 'open')
              .map((f) => (
                <SegmentedItem key={f} value={f}>
                  {t(`work.filters.${f}`)}
                </SegmentedItem>
              ))}
          </Segmented>
          {view === 'tasks' && (
            <Button
              size="sm"
              variant={flaggedOnly ? 'soft' : 'ghost'}
              aria-pressed={flaggedOnly}
              onClick={() => setParam('flagged', flaggedOnly ? null : '1')}
              className={cn(flaggedOnly && 'bg-warning-soft text-warning hover:bg-warning-soft/70')}
            >
              <Flag className={cn(flaggedOnly && 'fill-current')} />
              {t('work.flaggedOnly')}
            </Button>
          )}
        </div>
      </div>

      <div className="relative min-h-0 flex-1 overflow-y-auto scrollbar-thin" aria-busy={list.isFetching}>
        {list.isPending ? (
          <SkeletonList rows={6} label={t('common.loading')} className="p-4" />
        ) : list.isError ? (
          <ErrorState className="m-4" message={errorMessage(list.error, t)} onRetry={() => void list.refetch()} retrying={list.isFetching} />
        ) : items.length === 0 ? (
          <EmptyState
            compact
            icon={<ListChecks />}
            title={deferred || filter !== 'all' || flaggedOnly ? t('work.empty.filtered') : t(`work.empty.${view}.title`)}
            action={
              deferred || filter !== 'all' || flaggedOnly ? (
                <Button
                  size="sm"
                  onClick={() => {
                    setText('')
                    setParams(view === 'tasks' ? { view: 'tasks', filter: 'all' } : { filter: 'all' }, { replace: true })
                  }}
                >
                  <X />
                  {t('work.clearFilters')}
                </Button>
              ) : undefined
            }
          >
            {deferred || filter !== 'all' || flaggedOnly ? null : t(`work.empty.${view}.body`)}
          </EmptyState>
        ) : (
          <ul className="divide-y" aria-label={view === 'sessions' ? t('work.sessions') : t('work.tasks')}>
            {items.map((item) =>
              item.kind === 'session' ? (
                <li key={item.id}>
                  <Link
                    to={`/work/sessions/${item.id}${query}`}
                    aria-current={selected === item.id ? 'page' : undefined}
                    className="grid gap-2 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60"
                  >
                    <span className="flex items-start gap-2">
                      <StatusIcon status={item.status} className="mt-0.5" />
                      <span className="line-clamp-2 min-w-0 flex-1 font-medium">{item.title}</span>
                    </span>
                    <span className="flex items-center gap-3 pl-6 text-sm text-fg-muted">
                      <Progress value={item.completed_tasks} max={item.total_tasks} label={t('now.progressLabel', { done: item.completed_tasks, total: item.total_tasks })} className="w-20" tone={item.status === 'completed' ? 'success' : 'accent'} />
                      <span className="tabular">
                        {item.completed_tasks}/{item.total_tasks}
                      </span>
                      <RelativeTime value={item.updated_at} className="ml-auto" />
                    </span>
                  </Link>
                </li>
              ) : (
                <li key={item.id}>
                  <Link
                    to={`/work/tasks/${item.id}${query}`}
                    aria-current={selected === item.id ? 'page' : undefined}
                    className="flex items-start gap-2 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60"
                  >
                    <StatusIcon status={item.status} className="mt-0.5" />
                    <span className="min-w-0 flex-1">
                      <span className="line-clamp-2 font-medium">{item.title}</span>
                      <span className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-fg-muted">
                        <span className="tabular">{t('task.priorityValue', { value: item.priority })}</span>
                        {item.flagged && (
                          <span className="inline-flex items-center gap-1 text-warning">
                            <Flag aria-hidden className="size-3.5 fill-current" />
                            {t('task.flagged')}
                          </span>
                        )}
                        {!item.ready && item.status === 'open' && (
                          <span className="inline-flex items-center gap-1 text-danger">
                            <Lock aria-hidden className="size-3.5" />
                            {t('task.blocked')}
                          </span>
                        )}
                        <RelativeTime value={item.updated_at} className="ml-auto" />
                      </span>
                    </span>
                  </Link>
                </li>
              ),
            )}
          </ul>
        )}
      </div>
    </section>
  )
}
