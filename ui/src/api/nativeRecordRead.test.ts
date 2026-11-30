import { afterEach, expect, it, vi } from 'vitest'
import { nativeRecordRead } from './nativeRecordRead'
afterEach(() => vi.unstubAllGlobals())
it('keeps the server message and code of a failed read', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{"error":{"code":"invalid_native_input","message":"blank title"}}', { status: 400 })))
  await expect(nativeRecordRead('/memory/create', {})).rejects.toMatchObject({ status: 400, code: 'invalid_native_input', message: 'blank title' })
})
it('falls back to the status and code without a message', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response('{"error":{"code":"denied"}}', { status: 403 })))
  await expect(nativeRecordRead('/memory/get', {})).rejects.toThrow('Record request failed (HTTP 403, denied)')
})
