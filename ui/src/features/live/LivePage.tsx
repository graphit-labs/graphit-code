import { Link, useParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { MessagesSquare, Plus } from 'lucide-react'
import { useLiveSessions } from '@/api/queries'
import type { LiveSession } from '@/api/schemas'
import { BackLink } from '@/components/page'
import { Button } from '@/components/ui/button'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { useIsDesktop } from '@/lib/use-media'
import { cn } from '@/lib/utils'
import { NewSearch } from './NewSearch'
import { Transcript } from './Transcript'

/**
 * Live search: an agent answers a question by reading one or more systems through every
 * Graphit module (code, docs, memory, tasks and sessions), read-only, with its steps shown.
 */
export function LivePage() {
  const { t } = useTranslation()
  const { sessionId } = useParams()
  const desktop = useIsDesktop()
  const detail = sessionId ? <Transcript key={sessionId} id={sessionId} /> : <NewSearch />
  if (!desktop && sessionId) {
    return (
      <div className="mx-auto w-full max-w-3xl px-4 pb-10 pt-3">
        <BackLink to="/live" className="mb-3">
          {t('live.title')}
        </BackLink>
        {detail}
      </div>
    )
  }
  return (
    <div className="flex h-full min-h-0">
      {desktop && <SessionList selected={sessionId} className="w-[20rem] shrink-0 border-r xl:w-[22rem]" />}
      <div className="relative min-w-0 flex-1 overflow-y-auto scrollbar-thin">
        <div className="mx-auto w-full max-w-3xl px-4 pb-10 pt-5 sm:px-6">
          {detail}
          {!desktop && !sessionId && <SessionList className="mt-8 rounded-lg border" />}
        </div>
      </div>
    </div>
  )
}

function title(session: LiveSession) {
  return session.title ?? session.artifacts.map((a) => a.id).join(', ')
}

function SessionList({ selected, className }: { selected?: string; className?: string }) {
  const { t } = useTranslation()
  const sessions = useLiveSessions()
  return (
    <section aria-labelledby="live-sessions" className={cn('flex min-h-0 flex-col bg-surface', className)}>
      <div className="flex items-center justify-between gap-2 border-b px-4 pb-3 pt-5">
        <h1 id="live-sessions" className="text-xl font-semibold tracking-tight">
          {t('live.title')}
        </h1>
        <Button asChild size="sm" variant={selected ? 'secondary' : 'primary'}>
          <Link to="/live">
            <Plus />
            {t('live.new')}
          </Link>
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto scrollbar-thin">
        {sessions.isPending ? (
          <SkeletonList rows={4} label={t('common.loading')} className="p-4" />
        ) : sessions.isError ? (
          <ErrorState className="m-4" message={errorMessage(sessions.error, t)} onRetry={() => void sessions.refetch()} />
        ) : sessions.data.length === 0 ? (
          <EmptyState compact icon={<MessagesSquare />} title={t('live.list.empty.title')}>
            {t('live.list.empty.body')}
          </EmptyState>
        ) : (
          <ul className="divide-y" aria-label={t('live.list.label')}>
            {sessions.data.map((session) => (
              <li key={session.id}>
                <Link
                  to={`/live/${encodeURIComponent(session.id)}`}
                  aria-current={selected === session.id ? 'page' : undefined}
                  className="grid gap-1 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60"
                >
                  <span className="line-clamp-2 font-medium">{title(session)}</span>
                  <span className="flex items-center gap-2 text-sm text-fg-muted">
                    <span>{t(`live.state.${session.state}`)}</span>
                    <span aria-hidden>·</span>
                    <RelativeTime value={Date.parse(session.updated_at)} />
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  )
}
