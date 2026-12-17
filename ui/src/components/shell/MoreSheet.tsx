import { useState } from 'react'
import { NavLink } from 'react-router'
import { useTranslation } from 'react-i18next'
import { ChevronRight, KeyRound } from 'lucide-react'
import { useCapabilities } from '@/api/queries'
import { visibleNav } from '@/app/nav'
import { Button } from '@/components/ui/button'
import { Sheet } from '@/components/ui/dialog'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Separator } from '@/components/ui/separator'
import { MOCK_SCENARIOS, mockMode, mockScenario, setMock } from '@/mocks/control'
import { AiKeysDialog } from '@/features/account/AiKeysDialog'
import { cn } from '@/lib/utils'
import { AccountSummary } from './AccountMenu'
import { InlinePreferences } from './Preferences'

/** Phone sheet with the secondary areas, preferences and account. */
export function MoreSheet({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation()
  const caps = useCapabilities()
  const [keys, setKeys] = useState(false)
  const secondary = visibleNav(caps.data).filter((area) => !area.primary)

  return (
    <Sheet open={open} onOpenChange={onOpenChange} title={t('nav.more')} mobile>
      <div className="grid gap-4 overflow-y-auto px-5 pb-6 pt-2">
        <ul className="grid">
          {secondary.map((area) => (
            <li key={area.id}>
              <NavLink
                to={area.path}
                onClick={() => onOpenChange(false)}
                className={({ isActive }) =>
                  cn('flex min-h-12 items-center gap-3 rounded-md px-2 font-medium hover:bg-surface-2', isActive && 'text-accent')
                }
              >
                <area.icon aria-hidden className="size-5 text-fg-muted" />
                <span className="flex-1">{t(`nav.${area.id}`)}</span>
                <ChevronRight aria-hidden className="size-4 text-fg-subtle" />
              </NavLink>
            </li>
          ))}
        </ul>
        <Separator />
        <InlinePreferences />
        <Separator />
        <div className="-mx-2">
          <AccountSummary />
        </div>
        {caps.data?.mode === 'broker' && (
          <Button className="w-full" onClick={() => setKeys(true)}>
            <KeyRound />
            {t('aiKeys.menu')}
          </Button>
        )}
        <AiKeysDialog open={keys} onOpenChange={setKeys} />
        {import.meta.env.DEV && (
          <>
            <Separator />
            <div className="grid gap-2">
              <span className="text-sm font-medium text-fg-muted">{t('mock.title')}</span>
              <Segmented aria-label={t('mock.mode')} value={mockMode()} onValueChange={(v) => setMock('mode', v)} className="w-full">
                <SegmentedItem value="local" className="flex-1 justify-center">{t('mock.local')}</SegmentedItem>
                <SegmentedItem value="broker" className="flex-1 justify-center">{t('mock.broker')}</SegmentedItem>
              </Segmented>
              <Segmented aria-label={t('mock.data')} value={mockScenario()} onValueChange={(v) => setMock('scenario', v)} className="w-full">
                {MOCK_SCENARIOS.map((s) => (
                  <SegmentedItem key={s} value={s} className="flex-1 justify-center px-1 text-xs">
                    {t(`mock.scenarios.${s}`)}
                  </SegmentedItem>
                ))}
              </Segmented>
            </div>
          </>
        )}
      </div>
    </Sheet>
  )
}
