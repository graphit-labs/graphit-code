import { useState, type FormEvent } from 'react'
import { useNavigate, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Bot, Loader2, MessagesSquare, Search } from 'lucide-react'
import { useCapabilities, useLiveActions, useLiveAgents, useLiveCatalog, type LiveCreate } from '@/api/queries'
import { useProjectState } from '@/app/project'
import { Button } from '@/components/ui/button'
import { Input, Textarea } from '@/components/ui/input'
import { Field } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Checkbox } from '@/components/ui/switch'
import { errorMessage } from '@/lib/errors'
import { storage, store } from '@/lib/utils'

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
  // Until the user picks, the project open in the header is the source.
  const [chosen, setPicked] = useState<string[]>()
  const picked = chosen ?? (project?.dir ? [`${project.id}@${project.version}`] : [])
  const [binding, setBinding] = useState<string>()
  const [model, setModel] = useState<string>()
  const [question, setQuestion] = useState('')
  const { start, create } = useStart()

  if (agents.isPending) return <SkeletonList rows={4} label={t('common.loading')} />
  if (agents.isError) return <ErrorState message={errorMessage(agents.error, t)} onRetry={() => void agents.refetch()} />
  if (agents.data.length === 0) {
    return (
      <EmptyState icon={<Bot />} title={t('live.noAgent.title')}>
        {t('live.noAgent.body')}
      </EmptyState>
    )
  }
  const agent = agents.data.find((a) => a.binding === binding) ?? agents.data[0]!
  const chosenModel = model && agent.models.includes(model) ? model : (agent.models.find((m) => m === storage(MODEL_KEY)) ?? agent.default_model)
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
        </ul>
      </fieldset>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="live-agent" label={t('live.agent')}>
          <Select value={agent.binding} onValueChange={setBinding}>
            <SelectTrigger id="live-agent">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {agents.data.map((a) => (
                <SelectItem key={a.binding} value={a.binding}>
                  {t(`live.agents.${a.binding}`, { defaultValue: a.binding })}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        <Field id="live-model" label={t('live.model')}>
          <Select value={chosenModel} onValueChange={setModel}>
            <SelectTrigger id="live-model">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {agent.models.map((m) => (
                <SelectItem key={m} value={m}>
                  {m === agent.default_model ? t('live.defaultModel', { model: m }) : m}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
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

/** Broker accounts search installed Hub contexts with a Hub agent through Kiro. */
function BrokerForm() {
  const { t } = useTranslation()
  const catalog = useLiveCatalog()
  // `?hub=<type>:<id>@<version>` (from the Hub) starts with that installed context picked.
  const wanted = useSearchParams()[0].get('hub')
  const [chosen, setPicked] = useState<string[] | null>(null)
  const [agentId, setAgentId] = useState<string>()
  const [model, setModel] = useState(() => storage(MODEL_KEY) ?? '')
  const [question, setQuestion] = useState('')
  const { start, create } = useStart()
  if (catalog.isPending) return <SkeletonList rows={4} label={t('common.loading')} />
  if (catalog.isError) return <ErrorState message={errorMessage(catalog.error, t)} onRetry={() => void catalog.refetch()} />
  const binding = catalog.data.bindings.find((b) => b.available)
  const sources = catalog.data.entries.filter((e) => e.type !== 'agent' && !e.unavailable)
  const agents = catalog.data.entries.filter((e) => e.type === 'agent' && !e.unavailable)
  const project = catalog.data.projects[0]
  if (!binding || agents.length === 0 || !project) {
    return (
      <EmptyState icon={<MessagesSquare />} title={t('live.noAgent.title')}>
        {t('live.noAgent.broker')}
      </EmptyState>
    )
  }
  const picked = chosen ?? sources.filter((s) => s.ref.source === 'hub' && `${s.ref.type}:${s.ref.id}@${s.ref.version}` === wanted).map((s) => s.id)
  const agent = agents.find((a) => a.id === agentId) ?? agents[0]!
  const ready = picked.length > 0 && question.trim().length > 0 && model.trim().length > 0
  const submit = (event: FormEvent) => {
    event.preventDefault()
    if (!ready) return
    store(MODEL_KEY, model.trim())
    start({
      mode: 'broker',
      request_id: crypto.randomUUID(),
      project,
      binding: binding.binding,
      agent: agent.ref,
      artifacts: sources.filter((s) => picked.includes(s.id)).map((s) => s.ref),
      model: model.trim(),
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
        {/* Kiro takes any model id the account can use; there is no list to offer. */}
        <Field id="live-hub-model" label={t('live.model')} hint={t('live.modelHint')}>
          <Input id="live-hub-model" value={model} onChange={(e) => setModel(e.target.value)} className="font-mono" />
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
