import type { ReactNode } from 'react'
import { useCapabilities } from '@/api/queries'
import type { Capabilities } from '@/api/schemas'
import { NotFound } from '@/features/RouteError'

/** Renders children only when the server advertises the feature; otherwise the area does not exist. */
export function CapabilityGate({ feature, children }: { feature: keyof Capabilities['features']; children: ReactNode }) {
  const caps = useCapabilities()
  if (caps.isPending) return null
  return caps.data?.features[feature] ? <>{children}</> : <NotFound />
}
