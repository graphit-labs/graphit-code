import type { z } from 'zod'
import { rememberActors } from './actors'

/** Error envelope from the daemon: `{error:{code,message?}}`. */
export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message?: string,
  ) {
    super(message ?? code.replaceAll('_', ' '))
    this.name = 'ApiError'
  }
}

async function parse<T>(response: Response, schema: z.ZodType<T>): Promise<T> {
  const text = await response.text()
  let body: unknown = undefined
  if (text) {
    try {
      body = JSON.parse(text)
    } catch {
      // Some failures (graph query errors) arrive as plain text: show the server's words.
      if (!response.ok) throw new ApiError(response.status, `http_${response.status}`, text.trim().slice(0, 500))
      throw new ApiError(response.status, 'invalid_response')
    }
  }
  if (!response.ok) {
    const error = (body as { error?: { code?: string; message?: string } } | undefined)?.error
    throw new ApiError(response.status, error?.code ?? `http_${response.status}`, error?.message)
  }
  rememberActors((body as { actors?: unknown } | undefined)?.actors)
  const result = schema.safeParse(body)
  if (!result.success) {
    console.error('Unexpected response shape', response.url, result.error.issues)
    throw new ApiError(response.status, 'invalid_response')
  }
  return result.data
}

export async function get<T>(path: string, schema: z.ZodType<T>, signal?: AbortSignal): Promise<T> {
  const response = await fetch(path, { headers: { Accept: 'application/json' }, signal, credentials: 'same-origin' })
  return parse(response, schema)
}

/** Every daemon operation is a JSON POST marked as a UI request (the server rejects others). */
export function post<T>(path: string, body: unknown, schema: z.ZodType<T>, signal?: AbortSignal): Promise<T> {
  return send('POST', path, body, schema, signal)
}

export async function send<T>(method: 'POST' | 'PUT' | 'DELETE', path: string, body: unknown, schema: z.ZodType<T>, signal?: AbortSignal): Promise<T> {
  const response = await fetch(path, {
    method,
    headers: { 'Content-Type': 'application/json', Accept: 'application/json', 'X-Graphit-Request': 'ui' },
    body: JSON.stringify(body ?? {}),
    signal,
    credentials: 'same-origin',
  })
  return parse(response, schema)
}
