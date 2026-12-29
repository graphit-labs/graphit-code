import { useState, type FormEvent } from 'react'
import { useNavigate, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'
import { Bot, Loader2, MessagesSquare, Search } from 'lucide-react'
import { useCapabilities, useLiveActions, useLiveAgents, useLiveCatalog, type LiveCreate } from '@/api/queries'
import type { LiveSelection } from '@/api/schemas'
import { useProjectState } from '@/app/project'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Button } from '@/components/ui/button'
import { Input, Textarea } from '@/components/ui/input'
import { Field } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Checkbox } from '@/components/ui/switch'
import { AiKeyNotice } from '@/features/account/AiKeyNotice'
import { errorMessage } from '@/lib/errors'
import { storage, store } from '@/lib/utils'
import { pickModel } from './agent'
import { AgentUnavailable } from './AgentUnavailable'
import { handoff, sameRelease } from './handoff'
import { ModelSelect } from './ModelSelect'

const MODEL_KEY = 'graphit.live.model'

/** Pick the systems to search and the agent, then ask the first question. */
export function NewSearch() {
  const { t } = useTranslation()
  const broker = useCapabilities().data?.mode === 'broker'
  return (
    <div className="grid gap-5">
      <header className="grid gap-1">
        <h2 className="text-xl font-semibold tracking-tight">{t('live.new')}</h2>
        <p className="text-fg-muted">{t('live.about')}</p>
      </header>
      {broker ? <BrokerForm /> : <LocalForm />}
    </div>
  )
}

function useStart() {
  const { create } = useLiveActions()
  const navigate = useNavigate()
  const start = (input: LiveCreate) => create.mutate(input, { onSuccess: (session) => navigate(`/live/${encodeURIComponent(session.id)}`) })
  return { start, create }
}

function titleOf(question: string) {
  const line = question.trim().split('\n')[0] ?? ''
  return line.length > 80 ? `${line.slice(0, 79)}…` : line
}

function LocalForm() {
  const { t } = useTranslation()
  const agents = useLiveAgents()
  const { projects, project } = useProjectState()
  const local = projects.filter((p) => p.dir)
  // A Hub context handed over from the Hub page, installed here or published.
  const context = handoff(useSearchParams()[0])
  const [withContext, setWithContext] = useState(true)
  // Until the user picks, the project open in the header is the source.
  const [chosen, setPicked] = useState<string[]>()
  const picked = chosen ?? (project?.dir ? [`${project.id}@${project.version}`] : [])
  const [model, setModel] = useState<string>()
  const [question, setQuestion] = useState('')
  const { start, create } = useStart()

  if (agents.isPending) return <SkeletonList rows={4} label={t('common.loading')} />
  if (agents.isError) return <ErrorState message={errorMessage(agents.error, t)} onRetry={() => void agents.refetch()} />
  // The server lists one agent: the user's default.
  const agent = agents.data[0]
  if (!agent) {
    return (
      <EmptyState icon={<Bot />} title={t('live.noAgent.title')}>
        {t('live.noAgent.body')}
      </EmptyState>
    )
  }
  if (!agent.available) return <AgentUnavailable agent={agent} />
  if (!project) return <ProjectGate><SkeletonList rows={4} label={t('common.loading')} /></ProjectGate>
  const chosenModel = pickModel(agent.models, model, storage(MODEL_KEY))
  const toggle = (key: string, on: boolean) => setPicked(on ? [...picked, key] : picked.filter((k) => k !== key))
  const ready = picked.length > 0 && question.trim().length > 0

  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!ready) return
    store(MODEL_KEY, chosenModel)
    start({
      mode: 'local',
      request_id: crypto.randomUUID(),
      sources: picked.map((key) => {
        const [project_id = '', project_version = ''] = key.split('@')
        return { project_id, project_version }
      }),
      contexts: context && withContext ? [context] : [],
      binding: agent.binding,
      model: chosenModel,
      title: titleOf(question),
      prompt: question.trim(),
    })
  }

  return (
    <form onSubmit={submit} className="grid gap-5">
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('live.sources.label')}</legend>
        <p className="text-sm text-fg-muted">{t('live.sources.hint')}</p>
        <ul className="grid gap-1 sm:grid-cols-2">
          {local.map((p) => {
            const key = `${p.id}@${p.version}`
            return (
              <li key={key}>
                <label className="flex min-h-11 items-center gap-3 rounded-md border px-3 py-2 hover:border-border-strong has-[[data-state=checked]]:border-accent has-[[data-state=checked]]:bg-accent-soft/40">
                  <Checkbox checked={picked.includes(key)} onCheckedChange={(on) => toggle(key, on === true)} />
                  <span className="min-w-0">
                    <span className="block truncate font-medium">{p.name}</span>
                    <span className="block truncate font-mono text-xs text-fg-muted">{p.version}</span>
                  </span>
                </label>
              </li>
            )
          })}
          {context && (
            <li>
              <label className="flex min-h-11 items-center gap-3 rounded-md border px-3 py-2 hover:border-border-strong has-[[data-state=checked]]:border-accent has-[[data-state=checked]]:bg-accent-soft/40">
                <Checkbox checked={withContext} onCheckedChange={(on) => setWithContext(on === true)} />
                <span className="min-w-0">
                  <span className="block truncate font-medium">{context.id}</span>
                  <span className="block truncate text-xs text-fg-muted">{contextNote(t, context)}</span>
                </span>
              </label>
            </li>
          )}
        </ul>
      </fieldset>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="live-agent" label={t('agent.default')}>
          <Input id="live-agent" value={agent.name} readOnly />
        </Field>
        <Field id="live-model" label={t('live.model')}>
          <ModelSelect id="live-model" models={agent.models} value={chosenModel} onChange={setModel} />
        </Field>
      </div>
      <Question value={question} onChange={setQuestion} />
      {create.isError && <ErrorState compact message={errorMessage(create.error, t)} />}
      <div>
        <Button type="submit" disabled={!ready || create.isPending}>
          {create.isPending ? <Loader2 className="motion-safe:animate-spin" /> : <Search />}
          {t('live.start')}
        </Button>
      </div>
    </form>
  )
}

function contextNote(t: TFunction, context: LiveSelection) {
  return context.source === 'published' ? t('live.sources.published', { provider: context.instance_id }) : `${t('live.sources.context')} · ${context.version}`
}

function Question({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const { t } = useTranslation()
  return (
    <Field id="live-question" label={t('live.question')} hint={t('live.questionHint')}>
      <Textarea
        id="live-question"
        rows={4}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) e.currentTarget.form?.requestSubmit()
        }}
      />
    </Field>
  )
}

/** Broker accounts search installed Hub contexts with a Hub agent on the default agent. */
function BrokerForm() {
  const { t } = useTranslation()
  const catalog = useLiveCatalog()
  // `?hub=<type>:<id>@<version>` (from the Hub) starts with that context picked; a published
  // release that is not installed is offered too.
  const wanted = handoff(useSearchParams()[0])
  const [chosen, setPicked] = useState<string[] | null>(null)
  const [agentId, setAgentId] = useState<string>()
  const [model, setModel] = useState<string>()
  const [question, setQuestion] = useState('')
  const { start, create } = useStart()
  if (catalog.isPending) return <SkeletonList rows={4} label={t('common.loading')} />
  if (catalog.isError) return <ErrorState message={errorMessage(catalog.error, t)} onRetry={() => void catalog.refetch()} />
  const binding = catalog.data.bindings[0]
  if (binding && !binding.available) return <AgentUnavailable agent={binding} />
  const installed = catalog.data.entries.filter((e) => e.type !== 'agent' && !e.unavailable)
  const published =
    wanted?.source === 'published' && !installed.some((s) => sameRelease(s.ref, wanted))
      ? [{ id: `published:${wanted.type}:${wanted.id}@${wanted.version}`, name: wanted.id, project_name: contextNote(t, wanted), type: wanted.type, ref: wanted }]
      : []
  const sources = [...installed, ...published]
  const agents = catalog.data.entries.filter((e) => e.type === 'agent' && !e.unavailable)
  const project = catalog.data.projects[0]
  if (!binding || agents.length === 0 || !project) {
    return (
      <ProjectGate>
        <EmptyState icon={<MessagesSquare />} title={t('live.noAgent.title')}>
          {t('live.noAgent.broker')}
        </EmptyState>
      </ProjectGate>
    )
  }
  const picked = chosen ?? sources.filter((s) => wanted && s.ref.source !== 'local' && sameRelease(s.ref, wanted)).map((s) => s.id)
  const agent = agents.find((a) => a.id === agentId) ?? agents[0]!
  const chosenModel = pickModel(binding.models, model, storage(MODEL_KEY))
  const ready = picked.length > 0 && question.trim().length > 0
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!ready) return
    store(MODEL_KEY, chosenModel)
    start({
      mode: 'broker',
      request_id: crypto.randomUUID(),
      project,
      binding: binding.binding,
      agent: agent.ref,
      artifacts: sources.filter((s) => picked.includes(s.id)).map((s) => s.ref),
      model: chosenModel,
      title: titleOf(question),
      prompt: question.trim(),
    })
  }
  return (
    <form onSubmit={submit} className="grid gap-5">
      <fieldset className="grid gap-2">
        <legend className="mb-1 text-sm font-medium">{t('live.sources.label')}</legend>
        <ul className="grid gap-1 sm:grid-cols-2">
          {sources.map((s) => (
            <li key={s.id}>
              <label className="flex min-h-11 items-center gap-3 rounded-md border px-3 py-2">
                <Checkbox checked={picked.includes(s.id)} onCheckedChange={(on) => setPicked(on === true ? [...picked, s.id] : picked.filter((k) => k !== s.id))} />
                <span className="min-w-0">
                  <span className="block truncate font-medium">{s.name}</span>
                  <span className="block truncate text-xs text-fg-muted">{s.project_name ?? s.type}</span>
                </span>
              </label>
            </li>
          ))}
        </ul>
      </fieldset>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="live-hub-agent" label={t('live.agent')}>
          <Select value={agent.id} onValueChange={setAgentId}>
            <SelectTrigger id="live-hub-agent">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {agents.map((a) => (
                <SelectItem key={a.id} value={a.id}>
                  {a.name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        <Field id="live-hub-model" label={t('live.model')}>
          <ModelSelect id="live-hub-model" models={binding.models} value={chosenModel} onChange={setModel} />
        </Field>
      </div>
      <AiKeyNotice />
      <Question value={question} onChange={setQuestion} />
      {create.isError && <ErrorState compact message={errorMessage(create.error, t)} />}
      <div>
        <Button type="submit" disabled={!ready || create.isPending}>
          {create.isPending ? <Loader2 className="motion-safe:animate-spin" /> : <Search />}
          {t('live.start')}
        </Button>
      </div>
    </form>
  )
}
