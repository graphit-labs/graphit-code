import { afterEach, describe, expect, it, vi } from 'vitest'
import { taskApi } from './task'
import { nativeRecordContexts } from './nativeRecordRead'
const selection = { project_dir: '/ÿp', project_id: 'project1', project_version: 'feature' }
afterEach(() => vi.unstubAllGlobals())
function stub(body: string, init?: ResponseInit) {
 const fetcher = vi.fn().mockImplementation(async () => new Response(body, init)); vi.stubGlobal('fetch', fetcher); return fetcher
}
const sent = (fetcher: ReturnType<typeof stub>, call = 0) => JSON.parse(fetcher.mock.calls[call][1].body)
describe('Task browser transport', () => {
 it.each(['task', 'ast', 'knowledge', 'memory', 'now', 'hub'] as const)('reads %s working contexts', async module => {
  const inventory = { contexts: [selection], current: selection, projects: [{ project_id: selection.project_id, name: 'Graphit Code' }] }
  const fetcher = stub(JSON.stringify(inventory))
  expect(module === 'task' ? await taskApi.contexts() : await nativeRecordContexts(module)).toEqual(inventory)
  expect(fetcher.mock.calls[0][0]).toBe(module === 'task' ? '/api/tasks/contexts' : module === 'now' ? '/api/now/web/contexts' : '/api/' + module + '/contexts')
 })
 it('runs find, get and session heads with the lean inputs', async () => {
  const fetcher = stub('{"items":[]}')
  const controller = new AbortController()
  await taskApi.find(selection, { kind: 'task', text: 'publication', mode: 'semantic', flagged: false, cursor: 'opaque+Ω==' }, controller.signal)
  await taskApi.getTask(selection, 'task1')
  await taskApi.getSession(selection, 'session1')
  await taskApi.sessionHeads(selection)
  expect(fetcher.mock.calls.map(call => call[0])).toEqual(['/api/tasks/catalogue', '/api/tasks/get', '/api/tasks/get', '/api/tasks/session-heads'])
  expect(sent(fetcher, 0)).toEqual({ selection, input: { kind: 'task', text: 'publication', mode: 'semantic', flagged: false, cursor: 'opaque+Ω==' } })
  expect(sent(fetcher, 1)).toEqual({ selection, input: { id: 'task1', history: true, comments: true } })
  expect(sent(fetcher, 2)).toEqual({ selection, input: { id: 'session1', history: true } })
  expect(sent(fetcher, 3)).toEqual({ selection })
  expect(fetcher.mock.calls[0][1]).toMatchObject({ method: 'POST', credentials: 'same-origin', signal: controller.signal })
  expect(fetcher.mock.calls[0][1].headers['X-Graphit-Request']).toBe('ui')
 })
 it('keeps u64 values exact', async () => {
  stub('{"kind":"task","id":"task1","revision":18446744073709551615}')
  expect((await taskApi.getTask(selection, 'task1')).revision).toBe(18446744073709551615n)
 })
 it('explains embedding failures and falls back to the server message', async () => {
  stub('{"error":{"code":"model_disabled","message":"disabled"}}', { status: 503 })
  await expect(taskApi.find(selection, { text: 'x', mode: 'semantic' })).rejects.toThrow('Embedding is disabled')
  stub('{"error":{"code":"missing_task","message":"Task not found"}}', { status: 404 })
  await expect(taskApi.getTask(selection, 'task1')).rejects.toThrow('Task not found')
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: false, status: 403, text: async () => '' }))
  await expect(taskApi.contexts()).rejects.toThrow('HTTP 403')
 })
})
