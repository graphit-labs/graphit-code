import { getApiBase } from '@/lib/utils'
import { parseNativeJson, stringifyNativeJson } from './nativeJson'
import type { TaskContexts } from './task'

export type ProjectReadModule = 'task' | 'memory' | 'knowledge' | 'ast' | 'now' | 'hub'
export type NativeRecordContexts = TaskContexts
export const nativeRecordContexts = (module: Exclude<ProjectReadModule, 'task'>, signal?: AbortSignal) =>
  nativeRecordRead<NativeRecordContexts>(module === 'now' ? '/now/web/contexts' : '/' + module + '/contexts', module === 'ast' || module === 'now' || module === 'hub' ? {} : { input: {} }, signal)

/** A failed record request; the server's own message, when it sent one, is the error text. */
export class NativeRecordReadError extends Error {
  constructor(public readonly status: number, public readonly code: string | null = null, public readonly detail: string | null = null) { super(detail || 'Record request failed (HTTP ' + status + (code ? ', ' + code : '') + ')') }
}

/** The `{error: {code, message}}` body of a failed record response. */
export function recordFailure(status: number, value: { error?: unknown }): NativeRecordReadError {
  const error = value.error && typeof value.error === 'object' ? value.error as { code?: unknown; message?: unknown } : {}
  const text = (field: unknown) => typeof field === 'string' && field ? field : null
  return new NativeRecordReadError(status, text(error.code), text(error.message))
}

export async function nativeRecordRead<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
  const response = await nativeRecordResponse(path, body, signal)
  if (!response.ok) {
    let failure = new NativeRecordReadError(response.status)
    try { failure = recordFailure(response.status, parseNativeJson<{ error?: unknown }>(await response.text())) } catch { /* Preserve the actual HTTP status when no JSON error is available. */ }
    throw failure
  }
  return parseNativeJson<T>(await response.text())
}

export function nativeRecordResponse(path: string, body: unknown, signal?: AbortSignal): Promise<Response> {
  return nativeRecordPost(path, stringifyNativeJson(body), { 'Content-Type': 'application/json' }, signal)
}

export function nativeRecordMultipartResponse(path: string, body: FormData, signal?: AbortSignal): Promise<Response> {
  return nativeRecordPost(path, body, {}, signal)
}

function nativeRecordPost(path: string, body: BodyInit, headers: Record<string, string>, signal?: AbortSignal): Promise<Response> {
  const base = getApiBase().replace(/\/$/, '')
  return fetch(base + (base.endsWith('/api') ? '' : '/api') + path, {
    method: 'POST', credentials: 'same-origin', signal,
    headers: { ...headers, 'X-Graphit-Request': 'ui' }, body,
  })
}
