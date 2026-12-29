import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { FolderGit2, RotateCw } from 'lucide-react'
import { useCapabilities } from '@/api/queries'
import { useProjectState } from '@/app/project'
import type { NavArea } from '@/app/nav'
import { Page, PageHeader } from '@/components/page'
import { Button } from '@/components/ui/button'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'

/** The server answered and has no project to show: what that means and what to do about it. */
export function NoProject({ compact = false }: { compact?: boolean }) {
  const { t } = useTranslation()
  const { retry, fetching } = useProjectState()
  const mode = useCapabilities().data?.mode ?? 'local'
  return (
    <EmptyState
      compact={compact}
      icon={<FolderGit2 />}
      title={t('project.empty.title')}
      action={
        <Button size="sm" variant="secondary" onClick={retry} disabled={fetching}>
          <RotateCw className={cn(fetching && 'motion-safe:animate-spin')} />
          {t('project.empty.check')}
        </Button>
      }
    >
      {t(`project.empty.${mode}`)}
    </EmptyState>
  )
}

/**
 * Stands in for content that needs a project. Its queries never start without one, so they would
 * show skeletons forever: this says instead that there is no project, or that the list failed.
 * `page` names the area when the whole page is gated; `when` turns the gate off for content that
 * needs no project (personal memory and Answers).
 */
export function ProjectGate({ page, when = true, compact, children }: { page?: NavArea['id']; when?: boolean; compact?: boolean; children: ReactNode }) {
  const { t } = useTranslation()
  const { project, loading, fetching, error, retry } = useProjectState()
  if (!when || project || loading) return <>{children}</>
  const state = error ? (
    <ErrorState compact={compact} title={t('project.loadFailedTitle')} message={errorMessage(error, t)} onRetry={retry} retrying={fetching} />
  ) : (
    <NoProject compact={compact} />
  )
  if (!page) return state
  return (
    <Page>
      <PageHeader title={t(`nav.${page}`)} />
      {state}
    </Page>
  )
}
