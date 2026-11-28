import { getApiBase } from '@/lib/utils'
import { useAppStore } from '@/store/appStore'

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message)
    this.name = 'ApiError'
  }
}

async function request<T>(
  path: string,
  options: RequestInit = {},
): Promise<T> {
  const base = getApiBase()

  const fullBase = base.endsWith('/api') ? base : `${base}/api`
  const cleanPath = path.startsWith('/api/') ? path.slice(4) : path

  const url = `${fullBase}${cleanPath}`

  if (options.method && options.method !== 'GET') {
    options.headers = { ...(options.headers ?? {}), 'X-Graphit-Request': 'ui' }
  }

  useAppStore.getState().incrementLoading()
  try {
    const res = await fetch(url, { credentials: 'same-origin', ...options })
    if (!res.ok) {
      let msg = `HTTP ${res.status}`
      try {
        const { error } = await res.json() as { error?: unknown }
        if (typeof error === 'string' && error.trim()) msg = error
        else if (error && typeof error === 'object') {
          if ('message' in error && typeof error.message === 'string' && error.message.trim()) msg = error.message
          else if ('code' in error && typeof error.code === 'string' && error.code.trim()) msg += ` (${error.code})`
        }
      } catch { /* Keep the HTTP status when no readable message was returned. */ }
      throw new ApiError(res.status, msg)
    }
    return await res.json() as T
  } finally {
    useAppStore.getState().decrementLoading()
  }
}

export const api = {
  get: <T>(path: string, options?: RequestInit) => request<T>(path, options),
  post: <T>(path: string, body: unknown) =>
    request<T>(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    }),
  patch: <T>(path: string, body: unknown) =>
    request<T>(path, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    }),
  delete: <T>(path: string) => request<T>(path, { method: 'DELETE' }),
}
