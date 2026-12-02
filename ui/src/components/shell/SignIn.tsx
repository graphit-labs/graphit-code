import { useEffect, useState, type ReactNode } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { LogIn } from 'lucide-react'
import { z } from 'zod'
import { ApiError, get, post } from '@/api/client'
import { capabilitiesQuery, sessionQuery, useCapabilities } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { Logo } from './Logo'

const providers = z.object({ providers: z.array(z.string()) })
const login = z.object({ authorization_url: z.string().url() })

/** Answers that mean the session or the daemon's provider changed under the open app. */
function changed(error: unknown): boolean {
  return error instanceof ApiError && (error.status === 401 || error.code === 'provider_changed' || error.code === 'local_origin_required')
}

/**
 * Broker daemons serve the UI only to signed-in people. Without a session the app shows this
 * page instead of the shell: one button per configured provider starts the Broker sign-in, which
 * returns to the daemon with the session cookie set.
 */
export function SignInGate({ children }: { children: ReactNode }) {
  const caps = useCapabilities()
  const session = useQuery({ ...sessionQuery, enabled: caps.data?.mode === 'broker' })
  const client = useQueryClient()
  // A session that ends while the app is open (expiry, sign-out elsewhere, the daemon's Broker
  // replaced) shows up as a 401 on some read or action, and a Broker added or removed as a 401
  // or a provider change: check the mode and the session again, so the sign-in page (or the
  // local app) replaces what is shown.
  useEffect(() => {
    const recheck = (event: { type: string; action?: { type: string; error?: unknown }; query?: { queryKey: readonly unknown[] } }) => {
      // The session and mode reads themselves are what show the sign-in page; never loop on them.
      if (event.query?.queryKey[0] === 'auth' || event.query?.queryKey[0] === 'capabilities') return
      if (event.type === 'updated' && event.action?.type === 'error' && changed(event.action.error)) {
        void client.invalidateQueries({ queryKey: capabilitiesQuery.queryKey })
        void client.invalidateQueries({ queryKey: sessionQuery.queryKey })
      }
    }
    const queries = client.getQueryCache().subscribe(recheck)
    const mutations = client.getMutationCache().subscribe(recheck)
    return () => {
      queries()
      mutations()
    }
  }, [client])
  if (caps.data?.mode !== 'broker') return <>{children}</>
  if (session.isError && session.error instanceof ApiError && session.error.status === 401) return <SignIn />
  return <>{children}</>
}

function SignIn() {
  const { t } = useTranslation()
  const list = useQuery({ queryKey: ['auth', 'providers'], queryFn: ({ signal }) => get('/auth/providers', providers, signal) })
  const [pending, setPending] = useState<string | null>(null)
  const [error, setError] = useState<unknown>(null)
  const start = async (provider: string) => {
    setPending(provider)
    setError(null)
    try {
      const { authorization_url } = await post('/auth/login', { provider }, login)
      window.location.assign(authorization_url)
    } catch (cause) {
      setError(cause)
      setPending(null)
    }
  }
  return (
    <main id="main" className="flex min-h-dvh items-center justify-center bg-bg px-4 py-10">
      <Card className="grid w-full max-w-sm gap-5 p-6">
        <div className="flex items-center gap-2 font-semibold">
          <Logo className="size-7" />
          Graphit
        </div>
        <div className="grid gap-1">
          <h1 className="text-xl font-semibold tracking-tight">{t('signIn.title')}</h1>
          <p className="text-fg-muted">{t('signIn.body')}</p>
        </div>
        {list.isPending ? (
          <SkeletonList rows={1} label={t('common.loading')} />
        ) : list.isError ? (
          <ErrorState compact message={errorMessage(list.error, t)} onRetry={() => void list.refetch()} retrying={list.isFetching} />
        ) : list.data.providers.length === 0 ? (
          <EmptyState compact title={t('signIn.none')} />
        ) : (
          <div className="grid gap-2">
            {list.data.providers.map((provider) => (
              <Button key={provider} variant="primary" disabled={pending !== null} onClick={() => void start(provider)}>
                <LogIn />
                {pending === provider ? t('signIn.opening') : t('signIn.with', { provider })}
              </Button>
            ))}
          </div>
        )}
        {error !== null && <ErrorState compact title={t('signIn.failed')} message={errorMessage(error, t)} />}
      </Card>
    </main>
  )
}
