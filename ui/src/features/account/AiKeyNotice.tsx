import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useAiKeys } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { AiKeysDialog } from './AiKeysDialog'
import { keyInUse, refused } from './keys'

/** Whose AI credential a run uses, with the way to change it. Nothing when there is no choice. */
export function AiKeyNotice() {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const keys = useAiKeys()
  if (!keys.data || keys.data.unavailable || (!keys.data.agent?.accepts.length && !refused(keys.data))) return null
  const active = keyInUse(keys.data)
  const provider = keys.data.providers.find((p) => p.id === active?.provider)?.name
  const blocked = refused(keys.data)
  return (
    <p className={blocked ? 'flex flex-wrap items-center gap-x-2 text-sm text-danger' : 'flex flex-wrap items-center gap-x-2 text-sm text-fg-muted'}>
      {blocked
        ? t('aiKeys.noticeRefused', { agent: keys.data.agent?.name })
        : active
          ? t('aiKeys.noticeOwn', {
              provider,
              kind: t(`aiKeys.kinds.${active.kind}`),
            })
          : t('aiKeys.noticeServer')}
      <Button type="button" variant="link" size="sm" onClick={() => setOpen(true)}>
        {t(active || blocked ? 'aiKeys.change' : 'aiKeys.useOwn')}
      </Button>
      <AiKeysDialog open={open} onOpenChange={setOpen} />
    </p>
  )
}
