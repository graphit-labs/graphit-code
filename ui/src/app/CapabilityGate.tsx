import type { ReactNode } from 'react'
import { useCapabilities } from '@/api/queries'
import type { Capabilities } from '@/api/schemas'
import { Page } from '@/components/page'
import { NotFound } from '@/features/RouteError'
import { AgentUnavailable } from '@/features/live/AgentUnavailable'

/**
 * Renders children only when the server advertises the feature; otherwise the area does not
 * exist. A feature that runs on the default agent (`agent`) says why when that agent cannot run.
 */
export function CapabilityGate({ feature, agent = false, children }: { feature: keyof Capabilities['features']; agent?: boolean; children: ReactNode }) {
  const caps = useCapabilities()
  if (caps.isPending) return null
  if (caps.data?.features[feature]) return <>{children}</>
  if (agent && caps.data && !caps.data.agent.available) {
    return (
      <Page>
        <AgentUnavailable agent={caps.data.agent} />
      </Page>
    )
  }
  return <NotFound />
}
