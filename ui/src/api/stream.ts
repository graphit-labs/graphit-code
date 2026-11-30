import { ApiError } from './client'

/**
 * Agent replies (Knowledge Ask) arrive either as one JSON body or as server-sent events:
 * `progress` events while the agent works, then `final` with the result or `error`.
 */
export async function postStream<T>(path: string, body: unknown, onProgress?: (event: Record<string, unknown>) => void, signal?: AbortSignal): Promise<T> {
  const response = await fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'text/event-stream, application/json', 'X-Graphit-Request': 'ui' },
    body: JSON.stringify(body),
    signal,
    credentials: 'same-origin',
  })
  const failure = (value: unknown, status = response.status) => {
    const error = (value as { error?: { code?: string; message?: string } | string } | undefined)?.error
    if (typeof error === 'string') return new ApiError(status, 'agent_failed', error)
    return new ApiError(status, error?.code ?? `http_${status}`, error?.message)
  }
  if (!response.ok || !response.headers.get('content-type')?.includes('text/event-stream')) {
    const text = await response.text()
    let value: unknown
    try {
      value = text ? JSON.parse(text) : undefined
    } catch {
      throw new ApiError(response.status, 'invalid_response')
    }
    if (!response.ok || (value as { error?: unknown } | undefined)?.error) throw failure(value)
    return value as T
  }
  const reader = response.body!.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  let result: T | undefined
  const consume = (block: string) => {
    let name = 'message'
    const data: string[] = []
    for (const line of block.split('\n')) {
      if (line.startsWith('event:')) name = line.slice(6).trim()
      if (line.startsWith('data:')) data.push(line.slice(5).trimStart())
    }
    if (!data.length) return
    const value = JSON.parse(data.join('\n')) as unknown
    if (name === 'progress') onProgress?.(value as Record<string, unknown>)
    else if (name === 'final') result = value as T
    else if (name === 'error') throw failure(value, 200)
  }
  try {
    for (;;) {
      const { value, done } = await reader.read()
      buffer = (buffer + decoder.decode(value, { stream: !done })).replace(/\r\n/g, '\n')
      let end: number
      while ((end = buffer.indexOf('\n\n')) >= 0) {
        consume(buffer.slice(0, end))
        buffer = buffer.slice(end + 2)
      }
      if (done) break
    }
    if (buffer.trim()) consume(buffer)
  } finally {
    reader.releaseLock()
  }
  if (result === undefined) throw new ApiError(200, 'invalid_response')
  return result
}
