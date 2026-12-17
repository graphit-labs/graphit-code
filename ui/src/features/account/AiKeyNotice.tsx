import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useAiKeys } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { AiKeysDialog } from './AiKeysDialog'
import { keyInUse } from './keys'

/** Whose AI key a run uses, with the way to change it. Nothing when there is no choice. */
export function AiKeyNotice() {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const keys = useAiKeys()
  if (!keys.data || keys.data.unavailable || !keys.data.agent?.providers.length) return null
  const active = keyInUse(keys.data)
  const provider = keys.data.providers.find((p) => p.id === active?.provider)?.name
  return (
    <p className="flex flex-wrap items-center gap-x-2 text-sm text-fg-muted">
      {active ? t('aiKeys.noticeOwn', { provider }) : t('aiKeys.noticeServer')}
      <Button type="button" variant="link" size="sm" onClick={() => setOpen(true)}>
        {t(active ? 'aiKeys.change' : 'aiKeys.useOwn')}
      </Button>
      <AiKeysDialog open={open} onOpenChange={setOpen} />
    </p>
  )
}
