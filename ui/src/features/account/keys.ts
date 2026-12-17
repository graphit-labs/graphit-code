import type { AiKeys } from '@/api/schemas'

/** The saved key the configured agent runs with, if any; without one it uses the server's. */
export function keyInUse(data: AiKeys): AiKeys['keys'][number] | undefined {
  return data.keys.find((key) => data.agent?.providers.includes(key.provider))
}
