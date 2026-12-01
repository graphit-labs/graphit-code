import type { ReactNode } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { ArrowRight, BookOpen, Brain, CheckCheck, CornerDownRight, ListChecks, RefreshCw, Sparkles } from 'lucide-react'
import { useCapabilities, useCatalogue, useNowSnapshot } from '@/api/queries'
import type { NowSnapshot } from '@/api/schemas'
import { useProject } from '@/app/project'
import { Actor, BlockedBadge, FlagBadge } from '@/components/domain'
import { Page, PageHeader, SectionTitle } from '@/components/page'
import { StatusDot } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Progress } from '@/components/ui/progress'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Tooltip } from '@/components/ui/tooltip'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'
import { LiveActivity } from './LiveActivity'

type Sections = NowSnapshot['snapshot']['sections']

/**
 * Home: what agents are doing in the current project, and what needs a human. With a Broker it
 * also follows, live, what every signed-in installation's agents are working on.
 */
export function NowPage() {
  const { t } = useTranslation()
  const project = useProject()
  const now = useNowSnapshot()
  const broker = useCapabilities().data?.mode === 'broker'
  const sections = now.data?.snapshot.sections

  return (
    <Page>
      <PageHeader
        title={t('now.title')}
        meta={
          now.data ? (
            <>
              <span className="inline-flex items-center gap-1.5">
                <StatusDot tone="success" pulse />
                {t('now.live')}
              </span>
              <span>
                {t('now.updated')} <RelativeTime value={now.data.snapshot.generated_at} />
              </span>
            </>
          ) : (
            <span>{project?.name}</span>
          )
        }
        actions={
          <Tooltip content={t('now.refresh')}>
            <Button variant="ghost" size="icon" aria-label={t('now.refresh')} onClick={() => void now.refetch()} disabled={now.isFetching}>
              <RefreshCw className={cn(now.isFetching && 'motion-safe:animate-spin')} />
            </Button>
          </Tooltip>
        }
      />

      {now.isError ? (
        <ErrorState title={t('now.error')} message={errorMessage(now.error, t)} onRetry={() => void now.refetch()} retrying={now.isFetching} />
      ) : (
        // Phones show "Needs attention" first; desktops put it at the top of the side column.
        <div className="flex flex-col gap-8 lg:grid lg:grid-cols-[minmax(0,2fr)_minmax(0,1fr)] lg:items-start lg:gap-6">
          <div className="contents lg:flex lg:flex-col lg:gap-8">
            {broker && <LiveActivity className="order-2" />}
            <ActiveSessions sections={sections} className="order-3" />
            <ActiveTasks sections={sections} className="order-4" />
          </div>
          <div className="contents lg:flex lg:flex-col lg:gap-8">
            <NeedsAttention className="order-1" />
            <RecentMemories sections={sections} className="order-5" />
            <RecentDocs sections={sections} className="order-6" />
          </div>
        </div>
      )}
    </Page>
  )
}

function Section({
  id,
  title,
  count,
  action,
  className,
  children,
}: {
  id: string
  title: ReactNode
  count?: number | null
  action?: ReactNode
  className?: string
  children: ReactNode
}) {
  return (
    <section aria-labelledby={id} className={className}>
      <SectionTitle id={id} count={count} action={action}>
        {title}
      </SectionTitle>
      {children}
    </section>
  )
}

/** Loading, failed and no-corpus states shared by the snapshot sections. */
function SectionState({
  section,
  rows,
  emptyIcon,
  emptyTitle,
  emptyBody,
  children,
}: {
  section: Sections[keyof Sections] | undefined
  rows: number
  emptyIcon: ReactNode
  emptyTitle: string
  emptyBody: ReactNode
  children: ReactNode
}) {
  const { t } = useTranslation()
  const now = useNowSnapshot()
  if (!section) {
    return (
      <Card className="p-4">
        <SkeletonList rows={rows} label={t('common.loading')} />
      </Card>
    )
  }
  if (section.availability === 'failed') {
    return <ErrorState compact message={t(`now.sectionError.${section.error ?? 'unavailable'}`)} onRetry={() => void now.refetch()} retrying={now.isFetching} />
  }
  if (section.availability === 'no_corpus' || section.items.length === 0) {
    return (
      <Card>
        <EmptyState compact icon={emptyIcon} title={emptyTitle}>
          {emptyBody}
        </EmptyState>
      </Card>
    )
  }
  return <>{children}</>
}

function ActiveSessions({ sections, className }: { sections?: Sections; className?: string }) {
  const { t } = useTranslation()
  const section = sections?.sessions
  return (
    <Section
      id="now-sessions"
      title={t('now.sessions')}
      count={section?.total}
      className={className}
      action={
        <Link to="/work" className="inline-flex items-center gap-1 text-sm font-medium text-accent hover:underline">
          {t('now.allWork')} <ArrowRight aria-hidden className="size-3.5" />
        </Link>
      }
    >
      <SectionState
        section={section}
        rows={3}
        emptyIcon={<Sparkles />}
        emptyTitle={t('now.empty.sessions.title')}
        emptyBody={
          <>
            {t('now.empty.sessions.body')}{' '}
            <Link to="/status" className="font-medium text-accent hover:underline">
              {t('now.empty.sessions.link')}
            </Link>
          </>
        }
      >
        <ul className="grid gap-3 xl:grid-cols-2">
          {section?.items.map((session) => (
            <li key={session.id}>
              <SessionCard session={session} />
            </li>
          ))}
        </ul>
      </SectionState>
    </Section>
  )
}

function SessionCard({ session }: { session: Sections['sessions']['items'][number] }) {
  const { t } = useTranslation()
  const done = session.completed_tasks === session.total_tasks && session.total_tasks > 0
  return (
    <Card className="group relative flex h-full flex-col gap-3 p-4 transition-colors focus-within:border-accent hover:border-border-strong">
      <div className="flex items-start gap-2">
        <h3 className="min-w-0 flex-1 font-semibold leading-snug">
          <Link to={`/work/sessions/${session.id}`} className="outline-none after:absolute after:inset-0 after:rounded-lg focus-visible:underline">
            {session.title}
          </Link>
        </h3>
        <ArrowRight aria-hidden className="mt-0.5 size-4 shrink-0 text-fg-subtle transition-transform group-hover:translate-x-0.5 group-hover:text-fg-muted" />
      </div>
      <div className="grid gap-1.5">
        <Progress value={session.completed_tasks} max={session.total_tasks} tone={done ? 'success' : 'accent'} label={t('now.progressLabel', { done: session.completed_tasks, total: session.total_tasks })} />
        <div className="flex items-center justify-between text-sm text-fg-muted">
          <span className="tabular">{t('now.tasksDone', { done: session.completed_tasks, total: session.total_tasks })}</span>
          <RelativeTime value={session.updated_at} />
        </div>
      </div>
      <div className="min-h-10 rounded-md bg-surface-2 px-3 py-2 text-sm">
        {session.next_step ? (
          <p className="flex gap-1.5">
            <CornerDownRight aria-hidden className="mt-0.5 size-3.5 shrink-0 text-accent" />
            <span className="min-w-0 break-words">
              <span className="font-medium">{t('now.next')}</span> {session.next_step}
            </span>
          </p>
        ) : (
          <p className="break-words text-fg-muted">{session.progress_summary ?? t('now.noNextStep')}</p>
        )}
      </div>
      <Actor id={session.owner} className="text-sm" />
    </Card>
  )
}

function ActiveTasks({ sections, className }: { sections?: Sections; className?: string }) {
  const { t } = useTranslation()
  const section = sections?.tasks
  const sessionTitle = (id?: string | null) => sections?.sessions.items.find((s) => s.id === id)?.title
  return (
    <Section id="now-tasks" title={t('now.tasks')} count={section?.total} className={className}>
      <SectionState section={section} rows={3} emptyIcon={<ListChecks />} emptyTitle={t('now.empty.tasks.title')} emptyBody={t('now.empty.tasks.body')}>
        <Card>
          <ul className="divide-y">
            {section?.items.map((task) => (
              <li key={task.id}>
                <Link to={`/work/tasks/${task.id}`} className="flex flex-col gap-1 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2 sm:flex-row sm:items-center sm:gap-4">
                  <span className="min-w-0 flex-1">
                    <span className="block truncate font-medium">{task.title}</span>
                    {sessionTitle(task.session_id) && <span className="block truncate text-sm text-fg-muted">{sessionTitle(task.session_id)}</span>}
                  </span>
                  <span className="flex shrink-0 items-center gap-3 text-sm">
                    <Actor id={task.owner} />
                    <RelativeTime value={task.updated_at} className="text-fg-muted" />
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        </Card>
      </SectionState>
    </Section>
  )
}

function NeedsAttention({ className }: { className?: string }) {
  const { t } = useTranslation()
  const flagged = useCatalogue({ flagged: true, limit: 10 })
  const blocked = useCatalogue({ blocked: true, status: 'open', limit: 10 })
  const loading = flagged.isPending || blocked.isPending
  const error = flagged.error ?? blocked.error
  // A task can be both flagged and blocked: list it once with both reasons.
  const byId = new Map<string, { item: NonNullable<typeof flagged.data>['items'][number]; flagged: boolean; blocked: boolean }>()
  for (const item of (flagged.data?.items ?? []).filter((i) => i.kind === 'task' && i.status !== 'completed' && i.status !== 'cancelled')) {
    byId.set(item.id, { item, flagged: true, blocked: false })
  }
  for (const item of blocked.data?.items ?? []) {
    const known = byId.get(item.id)
    byId.set(item.id, { item, flagged: known?.flagged ?? false, blocked: true })
  }
  const items = [...byId.values()]
  return (
    <Section id="now-attention" title={t('now.attention')} count={loading || error ? undefined : items.length} className={className}>
      {loading ? (
        <Card className="p-4">
          <SkeletonList rows={2} label={t('common.loading')} />
        </Card>
      ) : error ? (
        <ErrorState compact message={errorMessage(error, t)} onRetry={() => void Promise.all([flagged.refetch(), blocked.refetch()])} />
      ) : items.length === 0 ? (
        <Card>
          <EmptyState compact icon={<CheckCheck />} title={t('now.empty.attention.title')}>
            {t('now.empty.attention.body')}
          </EmptyState>
        </Card>
      ) : (
        <Card className="border-warning/40">
          <ul className="divide-y">
            {items.map(({ item, flagged: isFlagged, blocked: isBlocked }) => (
              <li key={item.id}>
                <Link to={`/work/tasks/${item.id}`} className="flex items-start gap-3 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2">
                  <span className="min-w-0 flex-1">
                    <span className="line-clamp-2 font-medium">{item.title}</span>
                    <span className="mt-1 flex items-center gap-2 text-sm text-fg-muted">
                      {isFlagged && <FlagBadge />}
                      {isBlocked && <BlockedBadge />}
                      <RelativeTime value={item.updated_at} />
                    </span>
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        </Card>
      )}
    </Section>
  )
}

function RecentMemories({ sections, className }: { sections?: Sections; className?: string }) {
  const { t } = useTranslation()
  const section = sections?.memories
  return (
    <Section id="now-memories" title={t('now.memories')} count={section?.total} className={className}>
      <SectionState section={section} rows={3} emptyIcon={<Brain />} emptyTitle={t('now.empty.memories.title')} emptyBody={t('now.empty.memories.body')}>
        <Card>
          <ul className="divide-y">
            {section?.items.slice(0, 5).map((memory) => (
              <li key={memory.id}>
                <Link to={`/memory/project/${memory.id}`} className="block px-4 py-2.5 hover:bg-surface-2 focus-visible:-outline-offset-2">
                  <span className="line-clamp-2 text-base">{memory.title}</span>
                  <span className="mt-0.5 flex items-center gap-2 text-sm text-fg-muted">
                    <Actor id={memory.updated_by} />
                    <span aria-hidden>·</span>
                    <RelativeTime value={memory.updated_at} />
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        </Card>
      </SectionState>
    </Section>
  )
}

function RecentDocs({ sections, className }: { sections?: Sections; className?: string }) {
  const { t } = useTranslation()
  const section = sections?.knowledge
  return (
    <Section id="now-docs" title={t('now.docs')} count={section?.total} className={className}>
      <SectionState section={section} rows={2} emptyIcon={<BookOpen />} emptyTitle={t('now.empty.docs.title')} emptyBody={t('now.empty.docs.body')}>
        <Card>
          <ul className="divide-y">
            {section?.items.slice(0, 5).map((page) => (
              <li key={page.slug}>
                <Link to={`/docs/${encodeURIComponent(page.slug)}`} className="flex items-center gap-3 px-4 py-2.5 hover:bg-surface-2 focus-visible:-outline-offset-2">
                  <BookOpen aria-hidden className="size-4 shrink-0 text-fg-subtle" />
                  <span className="min-w-0 flex-1 truncate">{page.title}</span>
                  <RelativeTime value={page.updated_at} className="shrink-0 text-sm text-fg-muted" />
                </Link>
              </li>
            ))}
          </ul>
        </Card>
      </SectionState>
    </Section>
  )
}
