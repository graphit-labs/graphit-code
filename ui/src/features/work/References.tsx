import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { BookOpen, Brain, ListChecks, Workflow } from 'lucide-react'
import { useDocHeads, useMemory, useSessionRecord, useTaskRecord } from '@/api/queries'
import type { TaskRecord } from '@/api/schemas'
import { SectionTitle } from '@/components/page'

const ICON = { task: ListChecks, session: Workflow, memory: Brain, knowledge: BookOpen }

/** Records this one points at (decisions, docs, other tasks), as links into their areas. */
export function References({ references }: { references: TaskRecord['references'] }) {
  const { t } = useTranslation()
  if (references.length === 0) return null
  const href = (ref: TaskRecord['references'][number]) =>
    ref.context
      ? null // Installed contexts are read by agents, not browsed here.
      : ref.target_kind === 'task'
        ? `/work/tasks/${ref.id}`
        : ref.target_kind === 'session'
          ? `/work/sessions/${ref.id}`
          : ref.target_kind === 'memory'
            ? `/memory/${ref.scope.user ? 'user' : 'project'}/${ref.id}`
            : `/docs/${encodeURIComponent(ref.id)}`
  return (
    <section aria-labelledby="record-references">
      <SectionTitle id="record-references" count={references.length}>
        {t('references.title')}
      </SectionTitle>
      <ul className="grid gap-1.5">
        {references.map((ref, index) => {
          const Icon = ICON[ref.target_kind]
          const to = href(ref)
          const label = (
            <>
              <Icon aria-hidden className="size-4 shrink-0 text-fg-subtle" />
              <span className="shrink-0 text-fg-muted">{t(`references.kind.${ref.target_kind}`)}</span>
              <Title reference={ref} />
              {ref.relation && <span className="ml-auto shrink-0 text-xs text-fg-subtle">{ref.relation}</span>}
            </>
          )
          return (
            <li key={`${ref.target_kind}:${ref.id}:${index}`}>
              {to ? (
                <Link to={to} className="flex min-w-0 items-center gap-2 rounded-md px-2 py-1.5 hover:bg-surface-2 pointer-coarse:py-2.5">
                  {label}
                </Link>
              ) : (
                <span className="flex min-w-0 items-center gap-2 px-2 py-1.5">{label}</span>
              )}
            </li>
          )
        })}
      </ul>
    </section>
  )
}

/** The referenced record's title, falling back to its id while loading or when unreadable. */
function Title({ reference }: { reference: TaskRecord['references'][number] }) {
  const local = !reference.context
  const memory = useMemory(reference.scope.user ? 'user' : 'project', local && reference.target_kind === 'memory' ? reference.id : undefined)
  const task = useTaskRecord(local && reference.target_kind === 'task' ? reference.id : undefined)
  const session = useSessionRecord(local && reference.target_kind === 'session' ? reference.id : undefined)
  const docs = useDocHeads()
  const title =
    reference.target_kind === 'memory'
      ? memory.data?.title
      : reference.target_kind === 'knowledge'
        ? docs.data?.heads.find((h) => h.slug === reference.id)?.title
        : (task.data ?? session.data)?.title
  return title ? <span className="min-w-0 truncate">{title}</span> : <span className="min-w-0 truncate font-mono text-xs">{reference.id}</span>
}
