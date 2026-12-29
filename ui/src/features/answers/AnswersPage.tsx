import { useDeferredValue, useState } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { MessageSquareText, Search, Share2 } from 'lucide-react'
import { useAnswers, type AnswerItem, type AnswerScope } from '@/api/queries'
import { useProject } from '@/app/project'
import { Actor } from '@/components/domain'
import { InlineMarkdown } from '@/components/markdown'
import { Page, PageHeader } from '@/components/page'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Badge } from '@/components/ui/badge'
import { Input } from '@/components/ui/input'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { NotFound } from '@/features/RouteError'
import { errorMessage } from '@/lib/errors'
import { AnswerView } from './AnswerView'
import { OriginBadge } from './labels'
import { answersPath, answerPath } from './paths'

/**
 * Answers: explanations worth keeping. Every Live search answer lands in Mine; the ones someone
 * shared with the project are under Shared. An open Answer takes the whole page.
 */
export function AnswersPage() {
  const { scope, answerId } = useParams()
  if (answerId) {
    if (scope !== 'user' && scope !== 'project') return <NotFound />
    return <AnswerView key={`${scope}/${answerId}`} scope={scope} id={answerId} />
  }
  return <AnswerList />
}

function AnswerList() {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const scope: AnswerScope = params.get('tab') === 'shared' ? 'project' : 'user'
  const [text, setText] = useState(params.get('q') ?? '')
  const deferred = useDeferredValue(text.trim())
  const project = useProject()
  const list = useAnswers(scope, deferred)
  const items = list.data?.items ?? []

  const setTab = (tab: string) => {
    const next = new URLSearchParams(params)
    if (tab === 'shared') next.set('tab', 'shared')
    else next.delete('tab')
    setParams(next, { replace: true })
  }

  return (
    <Page className="max-w-4xl">
      <PageHeader title={t('answers.title')} description={t('answers.about')} />
      <Tabs value={scope === 'project' ? 'shared' : 'mine'} onValueChange={setTab}>
        <TabsList aria-label={t('answers.scope')}>
          <TabsTrigger value="mine">{t('answers.tabs.mine')}</TabsTrigger>
          <TabsTrigger value="shared">
            <Share2 aria-hidden />
            {t('answers.tabs.shared')}
          </TabsTrigger>
        </TabsList>
      </Tabs>
      <div className="relative mt-4">
        <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
        <Input type="search" value={text} onChange={(e) => setText(e.target.value)} placeholder={t('answers.search')} aria-label={t('answers.search')} className="pl-8" />
      </div>
      {scope === 'project' && project && (
        <p className="mt-2 text-sm text-fg-muted">{t('answers.sharedIn', { project: project.name, version: project.version ?? '—' })}</p>
      )}
      <div className="mt-4" aria-busy={list.isFetching}>
        {list.isPending && list.fetchStatus !== 'idle' ? (
          <SkeletonList rows={5} label={t('common.loading')} />
        ) : list.isError ? (
          <ErrorState message={errorMessage(list.error, t)} onRetry={() => void list.refetch()} retrying={list.isFetching} />
        ) : items.length === 0 ? (
          <ProjectGate when={scope === 'project'}>
            <EmptyState icon={<MessageSquareText />} title={deferred ? t('answers.empty.filtered') : t(`answers.empty.${scope}.title`)}>
              {deferred ? null : t(`answers.empty.${scope}.body`)}
            </EmptyState>
          </ProjectGate>
        ) : (
          <ul className="divide-y rounded-lg border bg-surface" aria-label={t('answers.listLabel')}>
            {items.map((item) => (
              <li key={item.id}>
                <AnswerRow item={item} scope={scope} search={deferred} />
              </li>
            ))}
          </ul>
        )}
      </div>
    </Page>
  )
}

function AnswerRow({ item, scope, search }: { item: AnswerItem; scope: AnswerScope; search: string }) {
  const { t } = useTranslation()
  const detail = item.snippet ?? (item.question.trim() !== item.title.trim() ? item.question : undefined)
  return (
    <Link to={answerPath(scope, item.id)} state={{ back: answersPath(scope, search) }} className="grid gap-1.5 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2">
      <span className="line-clamp-2 font-medium">{item.title}</span>
      {detail && <InlineMarkdown className="line-clamp-2 text-sm text-fg-muted">{detail}</InlineMarkdown>}
      <span className="flex flex-wrap items-center gap-2 text-sm text-fg-muted">
        {item.origin && <OriginBadge origin={item.origin} />}
        {item.revision > 1 && <Badge tone="outline">{t('answers.revisions', { count: item.revision })}</Badge>}
        {scope === 'project' && item.shared_from && (
          <span className="flex min-w-0 items-center gap-1">
            {t('answers.sharedBy')} <Actor id={item.shared_from.shared_by} />
          </span>
        )}
        <RelativeTime value={item.updated_at} className="ml-auto" />
      </span>
    </Link>
  )
}
