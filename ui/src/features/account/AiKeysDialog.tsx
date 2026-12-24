import { useId, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { KeyRound, Trash2, TriangleAlert } from 'lucide-react'
import { useAiKeyActions, useAiKeys } from '@/api/queries'
import type { AiKeys, CredentialKind } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogBody, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input, Textarea } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RelativeTime } from '@/components/ui/relative-time'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { accepted, keyInUse, refused } from './keys'

/**
 * The signed-in person's own AI credentials: an API key, a subscription token or an agent's
 * login file. A saved credential the agent takes wins over the server's in every agent run made
 * for them; it is stored by the Broker and never shown again beyond its last characters.
 */
export function AiKeysDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation()
  const keys = useAiKeys(open)
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('aiKeys.title')}</DialogTitle>
          <DialogDescription>{t('aiKeys.description')}</DialogDescription>
        </DialogHeader>
        <DialogBody className="grid gap-4 pb-5">
          {keys.isPending ? (
            <SkeletonList rows={2} label={t('common.loading')} />
          ) : keys.isError ? (
            <ErrorState message={errorMessage(keys.error, t)} onRetry={() => void keys.refetch()} />
          ) : (
            <Keys data={keys.data} />
          )}
        </DialogBody>
      </DialogContent>
    </Dialog>
  )
}

function Keys({ data }: { data: AiKeys }) {
  const { t } = useTranslation()
  const { remove } = useAiKeyActions()
  const agent = data.agent?.name ?? t('agent.default')
  const name = (id: string) => data.providers.find((p) => p.id === id)?.name ?? id
  if (data.unavailable) {
    return (
      <p role="status" className="rounded-md bg-surface-2 p-3">
        {t(`aiKeys.unavailable.${data.unavailable}`, {
          defaultValue: t('aiKeys.unavailable.other'),
        })}
      </p>
    )
  }
  const accepts = data.agent?.accepts ?? []
  const active = keyInUse(data)
  const subscriptions = accepts.some((a) => a.kind !== 'api_key')
  return (
    <>
      {refused(data) ? (
        <p role="alert" className="flex gap-2 rounded-md bg-surface-2 p-3 text-danger">
          <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
          {t('aiKeys.refused', { agent })}
        </p>
      ) : (
        <p role="status">
          {active
            ? t('aiKeys.using', {
                agent,
                provider: name(active.provider),
                kind: t(`aiKeys.kinds.${active.kind}`),
              })
            : accepts.length
              ? t('aiKeys.usingServer', { agent })
              : t('aiKeys.agentTakesNone', { agent })}
        </p>
      )}
      {accepts.length > 0 && !subscriptions && <p className="text-sm text-fg-muted">{t('aiKeys.noSubscription', { agent })}</p>}
      {data.keys.length > 0 && (
        <ul aria-label={t('aiKeys.saved')} className="divide-y rounded-md border">
          {data.keys.map((key) => (
            <li key={key.provider} className="flex items-center gap-3 px-3 py-2">
              <KeyRound aria-hidden className="size-4 shrink-0 text-fg-muted" />
              <div className="min-w-0 flex-1">
                <p className="flex flex-wrap items-center gap-2 font-medium">
                  {name(key.provider)}
                  <span className="text-sm font-normal text-fg-muted">{t(`aiKeys.kinds.${key.kind}`)}</span>
                  {key.hint && <span className="font-mono text-sm text-fg-muted">…{key.hint}</span>}
                  {!accepted(data, key) && <Badge>{t('aiKeys.notUsed', { agent })}</Badge>}
                </p>
                <p className="text-sm text-fg-muted">
                  <RelativeTime value={key.updated_at} />
                </p>
              </div>
              <Button
                variant="ghost"
                size="icon"
                aria-label={t('aiKeys.remove', {
                  provider: name(key.provider),
                })}
                disabled={remove.isPending}
                onClick={() => remove.mutate(key.provider)}
              >
                <Trash2 />
              </Button>
            </li>
          ))}
        </ul>
      )}
      {remove.isError && (
        <p role="alert" className="text-danger">
          {errorMessage(remove.error, t)}
        </p>
      )}
      {accepts.length > 0 && <AddKey data={data} />}
    </>
  )
}

/** Save one credential the configured agent takes: pick the provider, then the kind. */
function AddKey({ data }: { data: AiKeys }) {
  const { t } = useTranslation()
  const id = useId()
  const { save } = useAiKeyActions()
  const accepts = data.agent?.accepts ?? []
  const providers = data.providers.filter((p) => accepts.some((a) => a.provider === p.id))
  const [provider, setProvider] = useState(providers[0]!.id)
  const kinds = accepts.filter((a) => a.provider === provider).map((a) => a.kind)
  const [chosen, setKind] = useState<CredentialKind>(kinds[0]!)
  const kind = kinds.includes(chosen) ? chosen : kinds[0]!
  const [key, setKey] = useState('')
  const agents = data.choices.find((c) => c.provider === provider && c.kind === kind)?.agents ?? []
  const saved = data.keys.find((k) => k.provider === provider)
  const submit = (event: FormEvent) => {
    event.preventDefault()
    // React bubbles through the portal: a form around the dialog must not submit too.
    event.stopPropagation()
    if (key.trim()) save.mutate({ provider, kind, key: key.trim() }, { onSuccess: () => setKey('') })
  }
  const pickProvider = (value: string) => {
    setProvider(value)
    setKind(accepts.find((a) => a.provider === value)!.kind)
  }
  return (
    <form onSubmit={submit} className="grid gap-3">
      <div className="grid gap-3 sm:grid-cols-2">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-provider`}>{t('aiKeys.provider')}</Label>
          <Select value={provider} onValueChange={pickProvider}>
            <SelectTrigger id={`${id}-provider`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {providers.map((p) => (
                <SelectItem key={p.id} value={p.id}>
                  {p.name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-kind`}>{t('aiKeys.kind')}</Label>
          <Select value={kind} onValueChange={(value) => setKind(value as CredentialKind)}>
            <SelectTrigger id={`${id}-kind`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {kinds.map((k) => (
                <SelectItem key={k} value={k}>
                  {t(`aiKeys.kinds.${k}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>
      <div id={`${id}-how`} className="grid gap-1 rounded-md bg-surface-2 p-3 text-sm">
        <p>
          {t(`aiKeys.how.${provider}.${kind}`, {
            defaultValue: t(`aiKeys.how.default.${kind}`),
          })}
        </p>
        {agents.length > 0 && <p className="text-fg-muted">{t('aiKeys.takenBy', { agents: agents.join(', ') })}</p>}
        {provider === 'anthropic' && kind === 'subscription_token' && <p className="text-fg-muted">{t('aiKeys.terms.anthropic')}</p>}
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-key`}>{t(`aiKeys.secret.${kind}`)}</Label>
        {kind === 'auth_file' ? (
          <Textarea
            id={`${id}-key`}
            rows={6}
            autoComplete="off"
            spellCheck={false}
            value={key}
            onChange={(event) => setKey(event.target.value)}
            aria-invalid={save.isError || undefined}
            aria-describedby={`${id}-how ${id}-stored`}
            className="font-mono text-sm"
          />
        ) : (
          <Input
            id={`${id}-key`}
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={key}
            onChange={(event) => setKey(event.target.value)}
            aria-invalid={save.isError || undefined}
            aria-describedby={`${id}-how ${id}-stored`}
            className="font-mono"
          />
        )}
        <p id={`${id}-stored`} className="text-sm text-fg-muted">
          {t(kind === 'auth_file' ? 'aiKeys.storedFile' : 'aiKeys.stored')}
        </p>
      </div>
      {save.isError && (
        <p role="alert" className="text-danger">
          {errorMessage(save.error, t)}
        </p>
      )}
      <div className="flex justify-end">
        <Button type="submit" disabled={!key.trim() || save.isPending}>
          {t(saved ? 'aiKeys.replace' : 'aiKeys.save')}
        </Button>
      </div>
    </form>
  )
}
