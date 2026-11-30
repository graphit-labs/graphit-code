import { beforeEach, expect, it, vi } from 'vitest'
import { api } from './client'
import { isCheckout, projectsApi, type ProjectRow } from './projects'
vi.mock('./client', () => ({ api: { get: vi.fn() } }))
beforeEach(() => vi.resetAllMocks())
const row = (id: string, dir: string | null): ProjectRow => ({ id, name: id, dir, version: dir && 'main', current: false, index_state: dir ? 'ready' : 'offline' })
it('reads every page by following the cursor', async () => {
  vi.mocked(api.get)
    .mockResolvedValueOnce({ items: [row('a', '/a')], cursor: 'g:1' })
    .mockResolvedValueOnce({ items: [row('b', null)] })
  expect((await projectsApi.list()).map(project => project.id)).toEqual(['a', 'b'])
  expect(api.get).toHaveBeenNthCalledWith(1, '/api/projects')
  expect(api.get).toHaveBeenNthCalledWith(2, '/api/projects?cursor=g%3A1')
})
it('tells a checkout from an offline project', () => {
  expect(isCheckout(row('a', '/a'))).toBe(true)
  expect(isCheckout(row('b', null))).toBe(false)
})
