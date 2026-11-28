import { afterEach, describe, expect, it, vi } from 'vitest'
import { nativeMemoryMutationApi } from './nativeMemoryMutation'
import { parseNativeJson } from './nativeJson'

const selection = { project_dir: '/ÿp', project_id: 'project1', project_version: ' literal version ' }
const draft = { title: ' Literal title ', body: '# Body\n', classification: 'decision' as const, important: true, mandatory: false, tags: ['literal,tag'] }
const id = '01ARZ3NDEKTSV4RRFFQ69G5FAV'
afterEach(() => vi.unstubAllGlobals())
describe('Memory writes', () => {
  it('sends lean project create, update and delete inputs and returns id and revision', async () => {
    const fetcher = vi.fn().mockImplementation(async () => new Response(`{"id":"${id}","revision":18446744073709551615}`))
    vi.stubGlobal('fetch', fetcher)
    const scope = { kind: 'project' as const, selection }, controller = new AbortController()
    expect(await nativeMemoryMutationApi.create(scope, draft, controller.signal)).toEqual({ id, revision: 18446744073709551615n })
    await nativeMemoryMutationApi.update(scope, { id, body: '# Literal\n' })
    await nativeMemoryMutationApi.remove(scope, id)
    expect(fetcher.mock.calls.map(call => call[0])).toEqual(['/api/memory/create', '/api/memory/update', '/api/memory/delete'])
    expect(parseNativeJson(fetcher.mock.calls[0][1].body)).toEqual({ selection, input: draft })
    expect(parseNativeJson(fetcher.mock.calls[1][1].body)).toEqual({ selection, input: { id, body: '# Literal\n' } })
    expect(parseNativeJson(fetcher.mock.calls[2][1].body)).toEqual({ selection, input: { id } })
    expect(fetcher.mock.calls[0][1].signal).toBe(controller.signal)
  })
  it('sends only the input for user memory', async () => {
    const fetcher = vi.fn().mockImplementation(async () => new Response(`{"id":"${id}","revision":1}`))
    vi.stubGlobal('fetch', fetcher)
    await nativeMemoryMutationApi.create({ kind: 'user' }, draft)
    expect(fetcher.mock.calls[0][0]).toBe('/api/user-memory/create')
    expect(parseNativeJson(fetcher.mock.calls[0][1].body)).toEqual({ input: draft })
  })
  it('surfaces the server error code', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response('{"error":{"code":"missing_memory","message":"Memory not found"}}', { status: 404 })))
    await expect(nativeMemoryMutationApi.remove({ kind: 'user' }, id)).rejects.toMatchObject({ status: 404, code: 'missing_memory' })
  })
})
