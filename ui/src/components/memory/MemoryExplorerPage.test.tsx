import '@/test/contextControls'
import { act, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { createMemoryRouter, MemoryRouter, Route, RouterProvider, Routes } from 'react-router-dom'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nativeMemoryApi, type NativeMemory, type NativeMemoryHistory, type NativeMemorySearch } from '@/api/nativeMemory'
import { nativeMemoryMutationApi } from '@/api/nativeMemoryMutation'
import { NativeRecordReadError } from '@/api/nativeRecordRead'
import { projectRecordHref } from '@/api/nativeRecordNavigation'
import { parseNativeJson } from '@/api/nativeJson'
import { useTaskWorkspace } from '@/components/task/taskWorkspaceState'
import { useAppStore } from '@/store/appStore'
import { RefreshContext, type Registration } from '@/components/layout/WorkspaceRefresh'
import MemoryExplorerPage from './MemoryExplorerPage'
vi.mock('@/api/nativeMemory', async original => ({ ...await original<typeof import('@/api/nativeMemory')>(), nativeMemoryApi: { list: vi.fn(), history: vi.fn(), get: vi.fn(), search: vi.fn() } }))
vi.mock('@/api/nativeMemoryMutation', async original => ({ ...await original<typeof import('@/api/nativeMemoryMutation')>(), nativeMemoryMutationApi: { create: vi.fn(), update: vi.fn(), remove: vi.fn() } }))
const selection = { project_dir: "/ÿp", project_id: 'project1', project_version: ' literal version ' }
const generation = { sdk_version: 18446744073709551615n, project_id: 'project1', project_version: selection.project_version, physical_branch: null, inherited_target: null }
const memory: NativeMemory = { id: 'memory1', revision: 9007199254740993n, title: 'Literal title', body: '# Literal title\n\n**Guidance** with [Source](https://example.com/source)\n', attributes: { classification: 'decision', important: true, mandatory: false }, tags: ['literal,tag', 'other'], references: [], reference_generation: 1, created_by: 'fixture creator', updated_by: 'fixture updater', created_at: 0, updated_at: 1 }
const history: NativeMemoryHistory = { creation: { actor: 'fixture creator', project_id: 'project1', operation_version: selection.project_version, input: { title: memory.title, body: memory.body, attributes: memory.attributes, tags: memory.tags, references: [] }, memory }, current: memory, deleted: false, revisions: [], generation }
const published = { state: 'published' as const, generation, memories: [memory] }
const written = { id: memory.id, revision: memory.revision }
function page(path = projectRecordHref('memory', memory.id, selection)) { return render(<MemoryRouter initialEntries={[path]}><Routes><Route path="/memory/explorer/:scopeId/:memoryId?" element={<MemoryExplorerPage />} /></Routes></MemoryRouter>) }
function routedPage(register: (entry: Registration) => () => void = () => () => {}) {
 const router = createMemoryRouter([{ path: '/memory/explorer/:scopeId/:memoryId?', element: <MemoryExplorerPage /> }], { initialEntries: [projectRecordHref('memory', memory.id, selection)] })
 render(<RefreshContext.Provider value={{ register, scope: 'memory', refresh: async () => {}, refreshing: false, error: '' }}><RouterProvider router={router} /></RefreshContext.Provider>)
 return router
}
beforeEach(() => {
 vi.resetAllMocks()
 vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
 useTaskWorkspace.setState({ module: 'memory', selection, contexts: [selection], phase: 'ready', error: '' })
 useAppStore.setState({ activeProjectDir: '/unrelated', loadProjects: vi.fn(async () => {}) })
 vi.mocked(nativeMemoryApi.list).mockResolvedValue({ selection, native: published })
 vi.mocked(nativeMemoryApi.history).mockResolvedValue({ selection, native: history })
 vi.mocked(nativeMemoryApi.search).mockResolvedValue({ selection, native: { mode: 'fts', model: null, state: 'published', generation, total_hits: 1, hits: [{ current: memory, matched: memory, location: { kind: 'current' }, deleted: false, score: 0.25 }] } })
 vi.mocked(nativeMemoryMutationApi.create).mockResolvedValue(written)
 vi.mocked(nativeMemoryMutationApi.update).mockResolvedValue(written)
 vi.mocked(nativeMemoryMutationApi.remove).mockResolvedValue(written)
})
describe('native Memory product journeys', () => {
 it('keeps PROJECT idle without its own selection while USER remains independent', async () => {
  useTaskWorkspace.setState({ selection: null, phase: 'forbidden' })
  const idle = page('/memory/explorer/project'); await screen.findByText('Select a working context')
  expect(nativeMemoryApi.list).not.toHaveBeenCalled(); idle.unmount()
  vi.mocked(nativeMemoryApi.list).mockResolvedValue({ scope_id: 'fixture-user', currentOwner: { installation_id: 'fixture', identity: { issuer: 'fixture', subject: 'fixture' } }, native: { state: 'no_corpus' } })
  page('/memory/explorer/user'); await screen.findByText('No Memory corpus has been published')
  expect(nativeMemoryApi.list).toHaveBeenCalledWith({ kind: 'user', requested_scope_id: undefined }, {}, expect.any(AbortSignal))
  expect(useAppStore.getState().loadProjects).not.toHaveBeenCalled()
 })
 it('clears prior PROJECT guidance when the own-module context is removed', async () => {
  page('/memory/explorer/project'); await screen.findByRole('button', { name: memory.title })
  await act(async () => useTaskWorkspace.setState({ selection: null, contexts: [], phase: 'forbidden' }))
  expect(screen.queryByRole('button', { name: memory.title })).toBeNull()
  expect(screen.getByText('Select a working context')).toBeTruthy()
 })
 it('uses exact physical selection and SDK ordering without priority or date sorting', async () => {
  const other = { ...memory, id: 'memory2', title: 'Second SDK row', updated_at: 999, attributes: { ...memory.attributes, mandatory: true } }
  vi.mocked(nativeMemoryApi.list).mockResolvedValue({ selection, native: { ...published, memories: [memory, other] } })
  page('/memory/explorer/project'); await screen.findByRole('button', { name: other.title })
  expect(within(screen.getByRole('table')).getAllByRole('row').slice(1).map(row => within(row).getByRole('button').textContent)).toEqual([memory.title, other.title])
  expect(nativeMemoryApi.list).toHaveBeenCalledWith({ kind: 'project', selection }, {}, expect.any(AbortSignal))
 })
 it('keeps complete body and history mounted when the current row is clicked again', async () => {
  page(); await screen.findByRole('article', { name: 'Memory record' })
  const count = vi.mocked(nativeMemoryApi.history).mock.calls.length
  expect(within(screen.getByRole('article')).getAllByRole('heading', { name: memory.title })).toHaveLength(2)
  await userEvent.setup().click(within(screen.getByRole('table')).getByRole('button', { name: memory.title }))
  expect(nativeMemoryApi.history).toHaveBeenCalledTimes(count)
  expect(parseNativeJson(screen.getByText('Complete history document').parentElement!.querySelector('pre')!.textContent!)).toEqual(history)
 })
 it('renders rich snippet links outside the record button', async () => {
  page('/memory/explorer/project'); const link = await screen.findByRole('link', { name: 'Source' })
  expect(link.closest('button')).toBeNull(); expect(screen.getAllByText('Guidance').some(value => value.tagName === 'STRONG')).toBe(true)
 })
 it('forwards native boolean and classification filters inside the real search input', async () => {
  page('/memory/explorer/project'); await screen.findByRole('button', { name: memory.title })
  const user = userEvent.setup()
  await user.click(screen.getByLabelText('Filter memory type')); await user.click(screen.getByRole('option', { name: 'decision' }))
  await user.click(screen.getByLabelText('Filter importance')); await user.click(screen.getByRole('option', { name: 'Not important' }))
  await user.type(screen.getByLabelText('Search memories'), ' literal query ')
  await waitFor(() => expect(nativeMemoryApi.search).toHaveBeenLastCalledWith({ kind: 'project', selection }, { text: ' literal query ', top_k: 20, mode: 'fts', filter: { classification: 'decision', important: false }, include_deleted_history: false }, expect.any(AbortSignal)))
  await screen.findByText('Complete search result')
 })
 it('creates a memory with the lean input and opens it', async () => {
  page('/memory/explorer/project'); await screen.findByRole('button', { name: memory.title })
  const user = userEvent.setup(); await user.click(screen.getByRole('button', { name: 'Create memory' }))
  const form = screen.getByRole('dialog', { name: 'Create memory' })
  await user.type(within(form).getByLabelText('Memory title'), ' New title ')
  await user.type(within(form).getByLabelText('Memory content'), '# New body\n')
  await user.click(within(form).getByRole('button', { name: 'Create memory' }))
  await screen.findByText('Memory saved')
  expect(nativeMemoryMutationApi.create).toHaveBeenCalledWith({ kind: 'project', selection }, { title: ' New title ', body: '# New body\n', classification: 'fact', important: false, mandatory: false, tags: [] }, expect.any(AbortSignal))
  expect(screen.queryByRole('dialog')).toBeNull()
 })
 it('edits the current record without a revision check and keeps literal tags', async () => {
  page(); await screen.findByRole('button', { name: 'Edit' })
  const user = userEvent.setup(); await user.click(screen.getByRole('button', { name: 'Edit' }))
  const form = screen.getByRole('dialog', { name: 'Edit memory' })
  await user.clear(within(form).getByLabelText('Memory title')); await user.type(within(form).getByLabelText('Memory title'), 'Revised title')
  await user.click(within(form).getByRole('button', { name: 'Add tag' }))
  await user.type(within(form).getByLabelText('Tag 3'), 'new,tag')
  await user.click(within(form).getByRole('button', { name: 'Save memory' }))
  await screen.findByText('Memory saved')
  expect(nativeMemoryMutationApi.update).toHaveBeenCalledWith({ kind: 'project', selection }, { id: memory.id, title: 'Revised title', body: memory.body, classification: 'decision', important: true, mandatory: false, tags: ['literal,tag', 'other', 'new,tag'] }, expect.any(AbortSignal))
  expect(nativeMemoryApi.history).toHaveBeenCalledTimes(2)
 })
 it('removes a memory after confirmation and returns to the list', async () => {
  page(); await screen.findByRole('button', { name: 'Remove' })
  const user = userEvent.setup(); await user.click(screen.getByRole('button', { name: 'Remove' }))
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Cancel' }))
  expect(nativeMemoryMutationApi.remove).not.toHaveBeenCalled()
  await user.click(screen.getByRole('button', { name: 'Remove' }))
  await user.click(within(screen.getByRole('dialog', { name: 'Remove memory' })).getByRole('button', { name: 'Remove memory' }))
  await screen.findByText('Memory saved')
  expect(nativeMemoryMutationApi.remove).toHaveBeenCalledWith({ kind: 'project', selection }, memory.id, expect.any(AbortSignal))
  expect(screen.queryByRole('article', { name: 'Memory record' })).toBeNull()
 })
 it('keeps the draft open after a failed write', async () => {
  vi.mocked(nativeMemoryMutationApi.update).mockRejectedValueOnce(new NativeRecordReadError(503, 'store_unavailable'))
  page(); await screen.findByRole('button', { name: 'Edit' })
  const user = userEvent.setup(); await user.click(screen.getByRole('button', { name: 'Edit' }))
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Save memory' }))
  expect(await screen.findByText(/store_unavailable/)).toBeTruthy()
  expect(screen.getByRole('dialog', { name: 'Edit memory' })).toBeTruthy()
 })
 it('writes user memory with only its input', async () => {
  vi.mocked(nativeMemoryApi.list).mockRejectedValue(new Error('HTTP 403'))
  page('/memory/explorer/user'); await screen.findByText('HTTP 403')
  const user = userEvent.setup(); await user.click(screen.getByRole('button', { name: 'Create memory' }))
  const form = screen.getByRole('dialog'); await user.type(within(form).getByLabelText('Memory title'), 'Own guidance'); await user.type(within(form).getByLabelText('Memory content'), 'Own body')
  await user.click(within(form).getByRole('button', { name: 'Create memory' })); await screen.findByText('Memory saved')
  expect(nativeMemoryMutationApi.create).toHaveBeenCalledWith({ kind: 'user' }, expect.any(Object), expect.any(AbortSignal))
  expect(useAppStore.getState().loadProjects).not.toHaveBeenCalled()
 })
 it('distinguishes unavailable semantic search from empty keyword publication', async () => {
  vi.mocked(nativeMemoryApi.search).mockResolvedValueOnce({ selection, native: { mode: 'semantic', model: null, state: 'unavailable', reason: 'model_unavailable' } })
  page('/memory/explorer/project'); await screen.findByRole('button', { name: memory.title })
  const user = userEvent.setup(); await user.click(screen.getByLabelText('Memory search method')); await user.click(screen.getByRole('option', { name: 'Semantic' })); await user.type(screen.getByLabelText('Search memories'), 'guidance')
  await screen.findByText('Memory search unavailable'); expect(screen.queryByText('No memories match this view')).toBeNull()
  vi.mocked(nativeMemoryApi.search).mockResolvedValue({ selection, native: { mode: 'fts', model: null, state: 'published_empty', generation } })
  await user.click(screen.getByLabelText('Memory search method')); await user.click(screen.getByRole('option', { name: 'Keyword' })); await screen.findByText('The Memory search publication is empty')
 })
 it('opens the matched historical revision from a hybrid result and restores it through history', async () => {
  const current = { ...memory, revision: 9007199254740994n, title: 'Current guidance', body: 'Current content only.' }
  const archive = { kind: 'archived' as const, revision: memory.revision }
  vi.mocked(nativeMemoryApi.history).mockResolvedValue({ selection, native: { ...history, current, revisions: [{
   actor: 'fixture updater', project_id: 'project1', operation_version: selection.project_version,
   operation: { update: { title: 'Fixture revision' } }, before: memory, after: current,
  }] } })
  vi.mocked(nativeMemoryApi.search).mockResolvedValue({ selection, native: { state: 'published', mode: 'hybrid', model: null, generation, total_hits: 1, hits: [{
   current, lexical: { matched_revision: memory.revision, location: archive, score: 1 },
   semantic: { matched_revision: current.revision, location: { kind: 'current' }, distance: 0.2 }, score: 1,
  }] } })
  const router = routedPage()
  const user = userEvent.setup()
  await user.type(screen.getByLabelText('Search memories'), 'guidance')
  await user.click(await screen.findByRole('button', { name: 'Keyword match · revision 9007199254740993' }))
  const record = await screen.findByRole('article', { name: 'Memory record' })
  expect(within(record).getByText('Historical revision')).toBeTruthy()
  expect(document.activeElement).toBe(within(record).getAllByRole('heading', { name: memory.title })[0])
  expect(router.state.location.search).toContain('revision=9007199254740993')
  await user.click(screen.getByRole('button', { name: 'Semantic match · revision 9007199254740994' }))
  expect(within(record).getByRole('heading', { name: current.title })).toBeTruthy()
  await act(async () => { await router.navigate(-1) })
  expect(within(record).getByText('Historical revision')).toBeTruthy()
 })
 it('reports an unavailable explicit revision and opens the current revision only on request', async () => {
  page(projectRecordHref('memory', memory.id, selection) + '&revision=42')
  await screen.findByText('Memory revision unavailable')
  expect(screen.queryByRole('article', { name: 'Memory record' })).toBeNull()
  await userEvent.setup().click(screen.getByRole('button', { name: 'Open current revision' }))
  expect(await screen.findByRole('article', { name: 'Memory record' })).toBeTruthy()
 })
 it('aborts superseded search and ignores a late former-query result', async () => {
  let finish!: (value: { selection: typeof selection; native: NativeMemorySearch }) => void
  vi.mocked(nativeMemoryApi.search).mockImplementationOnce(() => new Promise(done => { finish = done }))
  page('/memory/explorer/project'); await screen.findByRole('button', { name: memory.title })
  const user = userEvent.setup(), query = screen.getByLabelText('Search memories')
  await user.type(query, 'first'); await waitFor(() => expect(nativeMemoryApi.search).toHaveBeenCalledOnce())
  const old = vi.mocked(nativeMemoryApi.search).mock.calls[0][2]!
  await user.clear(query); await user.type(query, 'latest'); await waitFor(() => expect(nativeMemoryApi.search).toHaveBeenCalledTimes(2))
  expect(old.aborted).toBe(true)
  await act(async () => finish({ selection, native: { mode: 'fts', model: null, state: 'published', generation, total_hits: 1, hits: [{ current: { ...memory, title: 'Stale search row' }, matched: memory, location: { kind: 'current' }, deleted: false, score: 0.1 }] } }))
  expect(screen.queryByRole('button', { name: 'Stale search row' })).toBeNull()
 })

})
