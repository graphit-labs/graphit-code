import type { AiKeys } from '@/api/schemas'

type Credential = { provider: string; kind: string }

/** Whether the configured agent takes this kind of credential from this provider. */
export function accepted(data: AiKeys, credential: Credential): boolean {
  return !!data.agent?.accepts.some((a) => a.provider === credential.provider && a.kind === credential.kind)
}

/** The saved credential the configured agent runs with, if any; without one it uses the server's. */
export function keyInUse(data: AiKeys): AiKeys['keys'][number] | undefined {
  return data.keys.find((key) => accepted(data, key))
}

/** The person saved credentials and the configured agent takes none: their runs are refused. */
export function refused(data: AiKeys): boolean {
  return !!data.agent && data.keys.length > 0 && !keyInUse(data)
}
