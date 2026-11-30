import { useState, type FormEvent } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { useMutation } from '@tanstack/react-query'
import { Loader2, MessageCircleQuestion } from 'lucide-react'
import { useCapabilities, useLiveCatalog, useSelection } from '@/api/queries'
import { postStream } from '@/api/stream'
import { Markdown } from '@/components/markdown'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/input'
import { Field } from '@/components/ui/label'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { pickModel } from '@/features/live/agent'
import { AgentUnavailable } from '@/features/live/AgentUnavailable'
import { ModelSelect } from '@/features/live/ModelSelect'
import { errorMessage } from '@/lib/errors'
import { storage, store } from '@/lib/utils'

type Answer = { answer: string; sources: string[] }
const MODEL_KEY = 'graphit.ask.model'

/**
 * Ask a question about the docs (Broker accounts). The default agent reads the best matching
 * pages and answers with its sources; when it cannot run, the popover says why.
 */
export function AskDocs() {
  const { t } = useTranslation()
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="secondary" size="sm" className="justify-start">
          <MessageCircleQuestion />
          {t('docs.ask.open')}
        </Button>
      </PopoverTrigger>
      <PopoverContent className="grid w-[min(28rem,calc(100vw-2rem))] gap-3 p-4">
        <AskPanel />
      </PopoverContent>
    </Popover>
  )
}

function AskPanel() {
  const { t } = useTranslation()
  const agent = useCapabilities().data?.agent
  const catalog = useLiveCatalog()
  if (agent && !agent.available) return <AgentUnavailable compact agent={agent} />
  if (catalog.isPending) return <SkeletonList rows={3} label={t('common.loading')} />
  if (catalog.isError) return <ErrorState compact message={errorMessage(catalog.error, t)} onRetry={() => void catalog.refetch()} />
  const binding = catalog.data.bindings[0]
  if (binding && !binding.available) return <AgentUnavailable compact agent={binding} />
  return <AskForm models={binding?.models ?? []} />
}

function AskForm({ models }: { models: Array<{ id: string; name: string }> }) {
  const { t } = useTranslation()
  const selection = useSelection()
  const [question, setQuestion] = useState('')
  const [picked, setModel] = useState<string>()
  const model = pickModel(models, picked, storage(MODEL_KEY))
  const [steps, setSteps] = useState(0)
  const ask = useMutation({
    mutationFn: () => {
      setSteps(0)
      return postStream<Answer>(
        '/api/knowledge/ask',
        { selection, input: { query: question.trim(), model, retrieval: { mode: 'fts', top_k: 5 } } },
        () => setSteps((n) => n + 1),
      )
    },
  })
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!question.trim()) return
    store(MODEL_KEY, model)
    ask.mutate()
  }
  return (
    <>
      <form onSubmit={submit} className="grid gap-3">
        <Field id="ask-question" label={t('docs.ask.question')}>
          <Textarea id="ask-question" value={question} onChange={(e) => setQuestion(e.target.value)} rows={3} />
        </Field>
        <Field id="ask-model" label={t('docs.ask.model')}>
          <ModelSelect id="ask-model" models={models} value={model} onChange={setModel} />
        </Field>
        <Button type="submit" disabled={ask.isPending || !question.trim()}>
          {ask.isPending && <Loader2 className="motion-safe:animate-spin" />}
          {ask.isPending ? t('docs.ask.thinking', { count: steps }) : t('docs.ask.submit')}
        </Button>
      </form>
      {ask.isError && <ErrorState compact message={errorMessage(ask.error, t)} />}
      {ask.data && (
        <div className="grid max-h-80 gap-2 overflow-y-auto rounded-md border p-3 scrollbar-thin" aria-live="polite">
          <Markdown className="text-base">{ask.data.answer}</Markdown>
          {ask.data.sources.length > 0 && (
            <p className="flex flex-wrap gap-2 text-sm text-fg-muted">
              {t('docs.ask.sources')}
              {ask.data.sources.map((slug) => (
                <Link key={slug} to={`/docs/${encodeURIComponent(slug)}`} className="font-mono text-accent hover:underline">
                  {slug}
                </Link>
              ))}
            </p>
          )}
        </div>
      )}
    </>
  )
}
