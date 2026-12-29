import { useRef, useState } from 'react'
import { Link, useLocation } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Lock, SearchX, Share2, Trash2, Undo2, Users } from 'lucide-react'
import { ApiError } from '@/api/client'
import { useAnswer, useAnswerHistory, useFeature, useSharedByMe, type AnswerScope } from '@/api/queries'
import type { RefineIntent } from '@/api/schemas'
import { Actor } from '@/components/domain'
import { Markdown } from '@/components/markdown'
import { BackLink } from '@/components/page'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { RelativeTime } from '@/components/ui/relative-time'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { errorMessage } from '@/lib/errors'
import { AnswerThread, type Draft, type Job } from './AnswerThread'
import { OriginBadge } from './labels'
import { answerPath, answersPath } from './paths'
import { RevisionHistory } from './RevisionHistory'
import { SelectionMenu, type Passage } from './SelectionMenu'
import { ShareDialog, type AnswerAction } from './ShareDialog'

/**
 * One Answer: its document, how it came to be, the conversation that refined it and every
 * revision. Selecting a passage offers to correct, clarify or expand it, or to ask about it.
 */
export function AnswerView({ scope, id }: { scope: AnswerScope; id: string }) {
  const { t } = useTranslation()
  const location = useLocation()
  const back = (location.state as { back?: string } | null)?.back ?? answersPath(scope)
  const detail = useAnswer(scope, id)
  const canRefine = useFeature('answer_refine')
  const sharedByMe = useSharedByMe(scope === 'project')
  const [tab, setTab] = useState('document')
  const [draft, setDraft] = useState<Draft>({ intent: 'correct', instruction: '' })
  const [jobs, setJobs] = useState<Job[]>([])
  const [action, setAction] = useState<AnswerAction | null>(null)
  const documentBox = useRef<HTMLDivElement>(null)
  const composer = useRef<HTMLTextAreaElement>(null)

  const header = (
    <BackLink to={back} className="mb-3">
      {t('answers.back')}
    </BackLink>
  )
  if (detail.isPending) {
    return (
      <div className="mx-auto w-full max-w-6xl px-4 pb-10 pt-3 sm:px-6">
        {header}
        <ProjectGate when={scope === 'project'}>
          <SkeletonList rows={8} label={t('common.loading')} />
        </ProjectGate>
      </div>
    )
  }
  if (detail.isError || !detail.data) {
    const missing = detail.error instanceof ApiError && detail.error.status === 404
    return (
      <div className="mx-auto w-full max-w-3xl px-4 pb-10 pt-3 sm:px-6">
        {header}
        {missing ? <Gone scope={scope} id={id} /> : <ErrorState message={errorMessage(detail.error, t)} onRetry={() => void detail.refetch()} retrying={detail.isFetching} />}
      </div>
    )
  }

  const { answer, thread = [] } = detail.data
  const pick = (intent: RefineIntent, passage: Passage) => {
    setDraft({ intent, passage, instruction: draft.instruction })
    composer.current?.focus()
  }
  const isSharer = scope === 'project' && !!sharedByMe.data?.has(answer.id)
  return (
    <div className="mx-auto w-full max-w-6xl px-4 pb-10 pt-3 sm:px-6">
      {header}
      <div className="grid grid-cols-[minmax(0,1fr)] gap-6 xl:grid-cols-[minmax(0,1fr)_24rem]">
        <article className="grid min-w-0 grid-cols-[minmax(0,1fr)] content-start gap-4">
          <header className="grid gap-2">
            <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
              <h1 className="min-w-0 flex-1 basis-64 break-words text-xl font-semibold tracking-tight">{answer.title}</h1>
              <div className="flex flex-wrap gap-2">
                {scope === 'user' && (
                  <Button size="sm" variant="secondary" onClick={() => setAction('share')}>
                    <Share2 />
                    {t('answers.share.action')}
                  </Button>
                )}
                {isSharer && (
                  <Button size="sm" variant="secondary" onClick={() => setAction('unshare')}>
                    <Undo2 />
                    {t('answers.unshare.action')}
                  </Button>
                )}
                <Button size="sm" variant="ghost" className="text-danger hover:bg-danger-soft" onClick={() => setAction('delete')}>
                  <Trash2 />
                  {t('common.delete')}
                </Button>
              </div>
            </div>
            <div className="flex flex-wrap items-center gap-2 text-sm text-fg-muted">
              {scope === 'user' ? (
                <Badge tone="outline">
                  <Lock aria-hidden />
                  {t('answers.scopeLabel.user')}
                </Badge>
              ) : (
                <Badge tone="accent">
                  <Users aria-hidden />
                  {t('answers.scopeLabel.project')}
                </Badge>
              )}
              <OriginBadge origin={answer.origin} />
              <span>{t('answers.history.revision', { revision: answer.revision })}</span>
              <span aria-hidden>·</span>
              <span className="flex items-center gap-1">
                {t('answers.updatedBy')} <Actor id={answer.updated_by} />
              </span>
              <RelativeTime value={answer.updated_at} />
              {answer.shared_from && (
                <span className="flex items-center gap-1">
                  <span aria-hidden>·</span> {t('answers.sharedBy')} <Actor id={answer.shared_from.shared_by} />
                </span>
              )}
            </div>
          </header>

          <Tabs value={tab} onValueChange={setTab}>
            <TabsList aria-label={t('answers.view')}>
              <TabsTrigger value="document">{t('answers.tabs.document')}</TabsTrigger>
              <TabsTrigger value="history">{t('answers.tabs.history', { count: answer.revision })}</TabsTrigger>
            </TabsList>
            <TabsContent value="document" className="pt-4">
              <div ref={documentBox} className="relative">
                <Card className="p-5">
                  <Markdown sourceOffsets>{answer.document}</Markdown>
                </Card>
                {canRefine && <SelectionMenu container={documentBox} source={answer.document} onPick={pick} />}
              </div>
              {canRefine && <p className="mt-2 text-sm text-fg-muted">{t('answers.selection.hint')}</p>}
            </TabsContent>
            <TabsContent value="history" className="pt-4">
              <RevisionHistory scope={scope} id={answer.id} />
            </TabsContent>
          </Tabs>
        </article>

        <aside aria-label={t('answers.thread.title')} className="min-w-0 xl:sticky xl:top-4 xl:max-h-[calc(100dvh-6rem)] xl:self-start xl:overflow-y-auto xl:scrollbar-thin">
          <AnswerThread
            answer={answer}
            scope={scope}
            thread={thread}
            draft={draft}
            onDraft={setDraft}
            jobs={jobs}
            onJob={(job) => setJobs((current) => [...current, job])}
            composer={composer}
            canRefine={canRefine}
          />
        </aside>
      </div>
      <ShareDialog answer={answer} scope={scope} action={action} onOpenChange={(open) => !open && setAction(null)} onReload={() => void detail.refetch()} />
    </div>
  )
}

/**
 * An Answer that is no longer here: shared into the project (a personal one), moved back to its
 * sharer (a shared one) or deleted. Its history says which.
 */
function Gone({ scope, id }: { scope: AnswerScope; id: string }) {
  const { t } = useTranslation()
  const history = useAnswerHistory(scope, id)
  const last = history.data?.revisions.at(-1)?.change
  const reason = last?.kind === 'deleted' ? last.reason : ''
  if (reason.startsWith('shared:')) {
    return (
      <EmptyState icon={<Share2 />} title={t('answers.gone.shared')} action={<Button asChild size="sm"><Link to={answerPath('project', id)}>{t('answers.gone.openShared')}</Link></Button>}>
        {t('answers.gone.sharedBody')}
      </EmptyState>
    )
  }
  if (reason.startsWith('unshared:')) {
    return (
      <EmptyState icon={<Undo2 />} title={t('answers.gone.unshared')} action={<Button asChild size="sm"><Link to={answerPath('user', id)}>{t('answers.gone.openUnshared')}</Link></Button>}>
        {t('answers.gone.unsharedBody')}
      </EmptyState>
    )
  }
  return (
    <EmptyState icon={<SearchX />} title={t('answers.gone.title')}>
      {t('answers.gone.body')}
    </EmptyState>
  )
}
