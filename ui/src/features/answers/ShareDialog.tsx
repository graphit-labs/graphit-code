import { useNavigate } from 'react-router'
import { useTranslation } from 'react-i18next'
import { RotateCw } from 'lucide-react'
import { ApiError } from '@/api/client'
import { useAnswerActions, type AnswerScope } from '@/api/queries'
import type { Answer } from '@/api/schemas'
import { useProject } from '@/app/project'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { ErrorState } from '@/components/ui/states'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { answerPath, answersPath } from './paths'

export type AnswerAction = 'share' | 'unshare' | 'delete'

/**
 * Share a personal Answer with the project, move a shared one back to the person who shared it
 * (only they may), or delete it. Each states what changes for whom. When the Answer changed
 * since it was read (`answer_changed`) or a refinement is still writing it (`answer_busy`), the
 * dialog says so and offers to read it again.
 */
export function ShareDialog({
  answer,
  scope,
  action,
  onOpenChange,
  onReload,
}: {
  answer: Answer
  scope: AnswerScope
  action: AnswerAction | null
  onOpenChange: (open: boolean) => void
  onReload: () => void
}) {
  const { t } = useTranslation()
  const project = useProject()
  const actions = useAnswerActions(scope)
  const toast = useToast()
  const navigate = useNavigate()
  const mutation = action === 'share' ? actions.share : action === 'unshare' ? actions.unshare : actions.remove
  const stale = mutation.error instanceof ApiError && mutation.error.status === 409
  const close = (open: boolean) => {
    if (!open) mutation.reset()
    onOpenChange(open)
  }
  const confirm = () =>
    mutation.mutate(
      { id: answer.id, revision: answer.revision },
      {
        onSuccess: () => {
          close(false)
          if (action === 'share') {
            toast({ tone: 'success', title: t('answers.share.done', { project: project?.name ?? '' }), description: answer.title })
            navigate(answerPath('project', answer.id))
          } else if (action === 'unshare') {
            toast({ tone: 'success', title: t('answers.unshare.done'), description: answer.title })
            navigate(answerPath('user', answer.id))
          } else {
            toast({ tone: 'success', title: t('answers.delete.done'), description: answer.title })
            navigate(answersPath(scope))
          }
        },
      },
    )
  const key = action ?? 'share'
  return (
    <ConfirmDialog
      open={action !== null}
      onOpenChange={close}
      title={t(`answers.${key}.title`)}
      impact={
        <>
          <p className="font-medium text-fg">{answer.title}</p>
          <p className="mt-1">
            {key === 'delete'
              ? t(`answers.delete.impact.${scope}`)
              : t(`answers.${key}.impact`, { project: project?.name ?? '', version: project?.version ?? '—' })}
          </p>
        </>
      }
      confirmLabel={t(`answers.${key}.confirm`)}
      tone={key === 'delete' ? 'danger' : 'primary'}
      pending={mutation.isPending || stale}
      onConfirm={confirm}
    >
      {mutation.isError && (
        <div className="grid gap-2">
          <ErrorState compact title={t(`answers.${key}.failed`)} message={errorMessage(mutation.error, t)} />
          {stale && (
            <Button
              size="sm"
              className="justify-self-start"
              onClick={() => {
                mutation.reset()
                onReload()
              }}
            >
              <RotateCw />
              {t('answers.reload')}
            </Button>
          )}
        </div>
      )}
    </ConfirmDialog>
  )
}
