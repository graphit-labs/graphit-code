import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { FlaskConical, KeyRound, LogOut, UserRound } from 'lucide-react'
import { sessionQuery, useCapabilities } from '@/api/queries'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Tooltip } from '@/components/ui/tooltip'
import { AiKeysDialog } from '@/features/account/AiKeysDialog'
import { MOCK_SCENARIOS, mockMode, mockScenario, setMock } from '@/mocks/control'

function initials(name: string) {
  return name
    .split(/[.\s_-]+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]!.toUpperCase())
    .join('')
}

export function AccountMenu() {
  const { t } = useTranslation()
  const session = useQuery(sessionQuery)
  const caps = useCapabilities()
  const broker = caps.data?.mode === 'broker'
  const name = session.data?.anonymous ? null : session.data?.username
  const [keys, setKeys] = useState(false)

  return (
    <>
    <DropdownMenu>
      <Tooltip content={t('account.label')}>
        <DropdownMenuTrigger asChild>
          <Button variant="ghost" size="icon" aria-label={t('account.label')} className="rounded-full">
            {name ? (
              <span className="inline-flex size-7 items-center justify-center rounded-full bg-accent-soft text-xs font-semibold text-accent-soft-fg">
                {initials(name)}
              </span>
            ) : (
              <UserRound />
            )}
          </Button>
        </DropdownMenuTrigger>
      </Tooltip>
      <DropdownMenuContent className="w-64">
        <AccountSummary />
        {broker && name && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem onSelect={() => setKeys(true)}>
              <KeyRound />
              {t('aiKeys.menu')}
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => void signOut()}>
              <LogOut />
              {t('account.signOut')}
            </DropdownMenuItem>
          </>
        )}
        {import.meta.env.DEV && __USE_MOCKS__ && (
          <>
            <DropdownMenuSeparator />
            <MockMenu />
          </>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
    <AiKeysDialog open={keys} onOpenChange={setKeys} />
    </>
  )
}

/** Ends the Broker session, then reloads so the sign-in page replaces the app. */
async function signOut() {
  await fetch('/auth/logout', { method: 'POST', credentials: 'same-origin', headers: { 'X-Graphit-Request': 'ui' } }).catch(() => undefined)
  window.location.assign('/')
}

export function AccountSummary() {
  const { t } = useTranslation()
  const session = useQuery(sessionQuery)
  const caps = useCapabilities()
  const broker = caps.data?.mode === 'broker'
  const name = session.data?.anonymous ? null : session.data?.username
  return (
    <div className="px-2 py-1.5">
      <p className="truncate font-medium">{name ?? t('account.localUser')}</p>
      <p className="text-sm text-fg-muted">{broker ? t('account.broker', { provider: session.data?.provider }) : t('account.local')}</p>
    </div>
  )
}

/** Dev-only: switch the mock server between deployments and data scenarios. */
export function MockMenu() {
  const { t } = useTranslation()
  return (
    <DropdownMenuSub>
      <DropdownMenuSubTrigger>
        <FlaskConical />
        {t('mock.title')}
      </DropdownMenuSubTrigger>
      <DropdownMenuSubContent className="w-56">
        <DropdownMenuLabel>{t('mock.mode')}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={mockMode()} onValueChange={(v) => setMock('mode', v)}>
          <DropdownMenuRadioItem value="local">{t('mock.local')}</DropdownMenuRadioItem>
          <DropdownMenuRadioItem value="broker">{t('mock.broker')}</DropdownMenuRadioItem>
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuLabel>{t('mock.data')}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={mockScenario()} onValueChange={(v) => setMock('scenario', v)}>
          {MOCK_SCENARIOS.map((scenario) => (
            <DropdownMenuRadioItem key={scenario} value={scenario}>
              {t(`mock.scenarios.${scenario}`)}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuSubContent>
    </DropdownMenuSub>
  )
}
