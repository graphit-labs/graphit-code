import { useId, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { KeyRound, Trash2 } from 'lucide-react'
import { useAiKeyActions, useAiKeys } from '@/api/queries'
import type { AiKeys } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogBody, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RelativeTime } from '@/components/ui/relative-time'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { keyInUse } from './keys'

/**
 * The signed-in person's own AI keys. A saved key wins over the server's in every agent run
 * made for them; it is stored by the Broker and never shown again beyond its last characters.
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
    return <p role="status" className="rounded-md bg-surface-2 p-3">{t(`aiKeys.unavailable.${data.unavailable}`, { defaultValue: t('aiKeys.unavailable.other') })}</p>
  }
  const usable = data.agent?.providers ?? []
  const active = keyInUse(data)
  return (
    <>
      <p role="status">
        {active ? t('aiKeys.using', { agent, provider: name(active.provider) }) : usable.length ? t('aiKeys.usingServer', { agent }) : t('aiKeys.agentTakesNone', { agent })}
      </p>
      {data.keys.length > 0 && (
        <ul aria-label={t('aiKeys.saved')} className="divide-y rounded-md border">
          {data.keys.map((key) => (
            <li key={key.provider} className="flex items-center gap-3 px-3 py-2">
              <KeyRound aria-hidden className="size-4 shrink-0 text-fg-muted" />
              <div className="min-w-0 flex-1">
                <p className="flex flex-wrap items-center gap-2 font-medium">
                  {name(key.provider)}
                  {key.hint && <span className="font-mono text-sm text-fg-muted">…{key.hint}</span>}
                  {!usable.includes(key.provider) && <Badge>{t('aiKeys.notUsed', { agent })}</Badge>}
                </p>
                <p className="text-sm text-fg-muted">
                  <RelativeTime value={key.updated_at} />
                </p>
              </div>
              <Button variant="ghost" size="icon" aria-label={t('aiKeys.remove', { provider: name(key.provider) })} disabled={remove.isPending} onClick={() => remove.mutate(key.provider)}>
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
      {usable.length > 0 && <AddKey providers={data.providers.filter((p) => usable.includes(p.id))} saved={data.keys.map((k) => k.provider)} />}
    </>
  )
}

function AddKey({ providers, saved }: { providers: AiKeys['providers']; saved: string[] }) {
  const { t } = useTranslation()
  const id = useId()
  const { save } = useAiKeyActions()
  const [provider, setProvider] = useState(providers[0]!.id)
  const [key, setKey] = useState('')
  const submit = (event: FormEvent) => {
    event.preventDefault()
    // React bubbles through the portal: a form around the dialog must not submit too.
    event.stopPropagation()
    if (key.trim()) save.mutate({ provider, key: key.trim() }, { onSuccess: () => setKey('') })
  }
  return (
    <form onSubmit={submit} className="grid gap-3">
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-provider`}>{t('aiKeys.provider')}</Label>
        <Select value={provider} onValueChange={setProvider}>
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
        <Label htmlFor={`${id}-key`}>{t('aiKeys.key')}</Label>
        <Input
          id={`${id}-key`}
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={key}
          onChange={(event) => setKey(event.target.value)}
          aria-invalid={save.isError || undefined}
          aria-describedby={`${id}-stored`}
          className="font-mono"
        />
        <p id={`${id}-stored`} className="text-sm text-fg-muted">
          {t('aiKeys.stored')}
        </p>
      </div>
      {save.isError && (
        <p role="alert" className="text-danger">
          {errorMessage(save.error, t)}
        </p>
      )}
      <div className="flex justify-end">
        <Button type="submit" disabled={!key.trim() || save.isPending}>
          {t(saved.includes(provider) ? 'aiKeys.replace' : 'aiKeys.save')}
        </Button>
      </div>
    </form>
  )
}
