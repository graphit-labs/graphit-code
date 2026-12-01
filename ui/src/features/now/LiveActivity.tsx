import type { ReactNode } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Bot, CornerDownRight, Monitor, User, Users } from 'lucide-react'
import { usePresence, useSessionProgress, type Presence, type PresenceUpdate } from '@/api/presence'
import { useSelection } from '@/api/queries'
import type { nowSession, nowTask } from '@/api/schemas'
import type { z } from 'zod'
import { Actor } from '@/components/domain'
import { SectionTitle } from '@/components/page'
import { Badge, StatusDot } from '@/components/ui/badge'
import { Card } from '@/components/ui/card'
import { Progress } from '@/components/ui/progress'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState } from '@/components/ui/states'
import { cn, shortId } from '@/lib/utils'

type Session = z.infer<typeof nowSession>
type Task = z.infer<typeof nowTask>

/** One piece of live work: a session with the tasks in progress under it, or a lone task. */
type Entry = {
  key: string
  instance: string
  /** The person whose installation this is, when the Broker names them. */
  person?: string
  own: boolean
  owner: string
  session?: Session
  tasks: Task[]
  updated_at: string
}

/** An installation online in the project with nothing to list: idle, or its work unreadable. */
type Quiet = { instance: string; person?: string; own: boolean; unreadable: boolean }

/**
 * Live entries from every installation in the project, this installation's first. Installations
 * that share a Broker task store all report the same records, so a piece of work belongs to the
 * online installation whose agents own it (or to this one when you own it), not to whichever
 * installation listed it first. Work whose owner is not online is not live: it is left out when
 * this installation reports it too (a shared record of someone who stopped), and otherwise stays
 * with the installation that reports it (its own store).
 */
function liveEntries(update: PresenceUpdate): { entries: Entry[]; quiet: Quiet[] } {
  const mine = update.viewer?.instance_id
  const instances = [...update.snapshot.instances].sort((a, b) => Number(b.instance_id === mine) - Number(a.instance_id === mine))
  const online = new Set(instances.map((i) => i.instance_id))
  const people = new Map(instances.map((i) => [i.instance_id, i.person]))
  const owners = new Map<string, string>()
  for (const [instance, actor] of Object.entries(update.agents ?? {})) if (online.has(instance)) owners.set(actor, instance)
  if (update.viewer && mine && online.has(mine)) owners.set(update.viewer.actor_id, mine)
  const own = instances.find((i) => i.instance_id === mine)?.now.sections
  const reportedHere = new Set([...(own?.sessions.items ?? []).map((s) => s.id), ...(own?.tasks.items ?? []).map((t) => t.id)])
  const home = (id: string, owner: string, reporter: string) => owners.get(owner) ?? (reporter === mine || reportedHere.has(id) ? undefined : reporter)

  const seen = new Set<string>()
  const entries: Entry[] = []
  for (const instance of instances) {
    const { sessions, tasks } = instance.now.sections
    for (const session of sessions.items) {
      if (seen.has(session.id)) continue
      seen.add(session.id)
      const at = home(session.id, session.owner, instance.instance_id)
      if (!at) continue
      entries.push({
        key: session.id,
        instance: at,
        person: people.get(at),
        own: at === mine,
        owner: session.owner,
        session,
        tasks: tasks.items.filter((task) => task.session_id === session.id),
        updated_at: session.updated_at,
      })
    }
    for (const task of tasks.items) {
      if (seen.has(task.id) || sessions.items.some((session) => session.id === task.session_id)) continue
      seen.add(task.id)
      const at = home(task.id, task.owner, instance.instance_id)
      if (at) entries.push({ key: task.id, instance: at, person: people.get(at), own: at === mine, owner: task.owner, tasks: [task], updated_at: task.updated_at })
    }
  }
  entries.sort((a, b) => Number(b.own) - Number(a.own))
  const quiet = instances
    .filter((instance) => !entries.some((entry) => entry.instance === instance.instance_id))
    .map(({ instance_id, person, now: { sections } }) => ({
      instance: instance_id,
      person,
      own: instance_id === mine,
      unreadable: sections.sessions.availability === 'failed' || sections.tasks.availability === 'failed',
    }))
  return { entries, quiet }
}

/** Broker mode: who is working on this project right now, live, yours apart from other people's. */
export function LiveActivity({ className }: { className?: string }) {
  const { t } = useTranslation()
  const selection = useSelection()
  const presence = usePresence(selection, !!selection?.project_dir)
  const update = presence.update
  const { entries, quiet } = update ? liveEntries(update) : { entries: [], quiet: [] }
  const mine = (item: { own: boolean }) => item.own
  const theirs = (item: { own: boolean }) => !item.own

  return (
    <section aria-labelledby="now-presence" aria-busy={presence.status === 'connecting' || presence.status === 'reconnecting'} className={className}>
      <SectionTitle id="now-presence" count={update ? entries.length : undefined} action={<PresenceState status={presence.status} />}>
        {t('now.presence.title')}
      </SectionTitle>
      {presence.status === 'denied' || presence.status === 'unavailable' ? (
        <Card>
          <EmptyState compact icon={<Users />} title={t(`now.presence.${presence.status}.title`)}>
            {t(`now.presence.${presence.status}.body`)}
          </EmptyState>
        </Card>
      ) : !update ? (
        <Card className="p-4">
          <SkeletonList rows={2} label={t('common.loading')} />
        </Card>
      ) : (
        <div className={cn('grid gap-4 transition-opacity', presence.status === 'reconnecting' && 'opacity-60')}>
          <Group label={t('now.presence.you')} icon={<User />} entries={entries.filter(mine)} quiet={quiet.filter(mine)} update={update} empty={t('now.presence.emptyYou')} />
          <Group label={t('now.presence.others')} icon={<Users />} entries={entries.filter(theirs)} quiet={quiet.filter(theirs)} update={update} empty={t('now.presence.emptyOthers')} />
        </div>
      )}
    </section>
  )
}

function PresenceState({ status }: { status: Presence['status'] }) {
  const { t } = useTranslation()
  const tone = status === 'live' ? 'success' : status === 'reconnecting' ? 'warning' : status === 'connecting' ? 'neutral' : 'danger'
  return (
    <span role="status" className="inline-flex items-center gap-1.5 text-sm text-fg-muted">
      <StatusDot tone={tone} pulse={status === 'live'} />
      {t(`now.presence.status.${status}`)}
    </span>
  )
}

function Group({ label, icon, entries, quiet, update, empty }: { label: string; icon: ReactNode; entries: Entry[]; quiet: Quiet[]; update: PresenceUpdate; empty: string }) {
  const { t } = useTranslation()
  return (
    <div role="group" aria-label={label} className="grid gap-2">
      <h3 className="flex items-center gap-1.5 text-sm font-medium text-fg-muted [&_svg]:size-3.5">
        {icon}
        {label}
        <span className="tabular text-fg-subtle">{entries.length}</span>
      </h3>
      {entries.length === 0 ? (
        quiet.length === 0 && <p className="rounded-lg border border-dashed px-4 py-3 text-sm text-fg-muted">{empty}</p>
      ) : (
        <ul className="grid gap-3 xl:grid-cols-2">
          {entries.map((entry) => (
            <li key={entry.key}>
              <LiveCard entry={entry} update={update} />
            </li>
          ))}
        </ul>
      )}
      {quiet.length > 0 && (
        <ul className="grid gap-1">
          {quiet.map((item) => (
            <li key={item.instance} className="flex min-w-0 items-center gap-2 rounded-lg border border-dashed px-4 py-2 text-sm text-fg-muted">
              <StatusDot tone={item.unreadable ? 'warning' : 'success'} />
              <Monitor aria-hidden className="size-3.5 shrink-0" />
              <span className="min-w-0">
                <span className="font-medium text-fg">
                  {item.own
                    ? t('now.presence.thisInstallation')
                    : item.person
                      ? t('now.presence.installationOf', { name: item.person })
                      : t('now.presence.installation', { id: shortId(item.instance, 6) })}
                </span>{' '}
                {t(item.unreadable ? 'now.presence.quiet.unreadable' : 'now.presence.quiet.idle')}
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

/** Who did this work: you, the agents of an installation, or another actor. */
function Who({ entry, update }: { entry: Entry; update: PresenceUpdate }) {
  const { t } = useTranslation()
  const short = shortId(entry.instance, 6)
  const named = (Icon: typeof User, label: string) => (
    <span className="inline-flex min-w-0 items-center gap-1 text-fg-muted">
      <Icon aria-hidden className="size-3.5 shrink-0" />
      <span className="truncate">{label}</span>
    </span>
  )
  if (entry.owner === update.viewer?.actor_id) return named(User, t('now.presence.you'))
  if (entry.owner === update.agents?.[entry.instance]) {
    if (entry.own) return named(Bot, t('now.presence.yourAgents'))
    return named(Bot, entry.person ? t('now.presence.agentsOf', { name: entry.person }) : t('now.presence.agentsOn', { id: short }))
  }
  return <Actor id={entry.owner} />
}

function LiveCard({ entry, update }: { entry: Entry; update: PresenceUpdate }) {
  const { t } = useTranslation()
  const session = entry.session
  const progress = useSessionProgress(entry.key, entry.updated_at, !!session)
  const note = progress.data
  const done = !!session && session.total_tasks > 0 && session.completed_tasks === session.total_tasks
  const title = session?.title ?? entry.tasks[0]?.title ?? entry.key
  const href = session ? `/work/sessions/${session.id}` : `/work/tasks/${entry.key}`
  return (
    <Card className={cn('flex h-full flex-col gap-3 p-4', entry.own ? 'border-accent/40' : undefined)}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
        <Badge tone={entry.own ? 'accent' : 'info'}>{entry.own ? t('now.presence.you') : t('now.presence.other')}</Badge>
        <Who entry={entry} update={update} />
        {/* The agents label already names the installation. */}
        {entry.owner !== update.agents?.[entry.instance] && (
          <span className="inline-flex min-w-0 items-center gap-1 text-fg-subtle">
            <Monitor aria-hidden className="size-3.5 shrink-0" />
            <span className="truncate">
              {entry.own
                ? t('now.presence.thisInstallation')
                : entry.person
                  ? t('now.presence.installationOf', { name: entry.person })
                  : t('now.presence.installation', { id: shortId(entry.instance, 6) })}
            </span>
          </span>
        )}
      </div>
      <h4 className="font-semibold leading-snug">
        <Link to={href} className="hover:underline focus-visible:underline">
          {title}
        </Link>
      </h4>
      {session && (
        <div className="grid gap-1.5">
          {session.total_tasks > 0 && (
            <Progress
              value={session.completed_tasks}
              max={session.total_tasks}
              tone={done ? 'success' : 'accent'}
              label={t('now.progressLabel', { done: session.completed_tasks, total: session.total_tasks })}
            />
          )}
          <div className="flex items-center justify-between gap-2 text-sm text-fg-muted">
            <span className="tabular">{t('now.tasksDone', { done: session.completed_tasks, total: session.total_tasks })}</span>
            <RelativeTime value={entry.updated_at} />
          </div>
        </div>
      )}
      {session && entry.tasks.length > 0 && (
        <ul className="grid gap-1 text-sm">
          {entry.tasks.map((task) => (
            <li key={task.id} className="flex min-w-0 items-center gap-1.5">
              <StatusDot tone="accent" pulse />
              <span className="shrink-0 text-fg-muted">{t('now.presence.workingOn')}</span>
              <Link to={`/work/tasks/${task.id}`} className="truncate font-medium hover:underline">
                {task.title}
              </Link>
            </li>
          ))}
        </ul>
      )}
      {!session && <RelativeTime value={entry.updated_at} className="text-sm text-fg-muted" />}
      {note && (
        <div className="rounded-md bg-surface-2 px-3 py-2 text-sm">
          {note.next_step ? (
            <p className="flex gap-1.5">
              <CornerDownRight aria-hidden className="mt-0.5 size-3.5 shrink-0 text-accent" />
              <span className="min-w-0 break-words">
                <span className="font-medium">{t('now.next')}</span> {note.next_step}
              </span>
            </p>
          ) : null}
          <p className={cn('break-words text-fg-muted', note.next_step && 'mt-1')}>{note.summary}</p>
        </div>
      )}
    </Card>
  )
}
