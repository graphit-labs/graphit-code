import '@/test/contextControls'
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { taskApi, TaskReadError, type TaskRecord } from '@/api/task'
import { parseNativeJson } from '@/api/nativeJson'
import { projectRecordHref } from '@/api/nativeRecordNavigation'
import { useTaskWorkspace } from './taskWorkspaceState'
import TaskExplorerPage from './TaskExplorerPage'
import { context, first, second, summary } from './task.test-fixtures'
vi.mock('@/api/task', async importOriginal => ({ ...await importOriginal<typeof import('@/api/task')>(), taskApi: { contexts: vi.fn(), find: vi.fn(), getTask: vi.fn() } }))
vi.mock('@/components/shared/RecordReferences', () => ({ RecordReferences: () => <h3>Record links</h3> }))
function SelectionLocation() { const location = useLocation(); return <output data-testid="location">{location.pathname + location.search}</output> }
function page(entry = '/task/explorer') { return render(<MemoryRouter initialEntries={[entry]}><SelectionLocation /><Routes><Route path="/task/explorer/:taskId?" element={<TaskExplorerPage />} /></Routes></MemoryRouter>) }
async function readBlob(blob: Blob) { return new Promise<string>(done => { const reader = new FileReader(); reader.onload = () => done(String(reader.result)); reader.readAsText(blob) }) }
afterEach(() => cleanup())
beforeEach(() => {
 vi.resetAllMocks()
 useTaskWorkspace.setState({ selection: context, contexts: [context], phase: 'ready', error: '' })
 vi.mocked(taskApi.find).mockImplementation(async (_, input) => input.cursor ? { items: [summary(second)] } : { items: [summary(first)], cursor: 'page-2' })
 vi.mocked(taskApi.getTask).mockImplementation(async (_, id) => id === 'task1' ? first : second)
})
describe('Task Explorer', () => {
 it('shows progress, acceptance, comments and history inline with the record', async () => {
  page()
  await screen.findByRole('heading', { name: 'Specification' })
  expect(taskApi.find).toHaveBeenCalledWith(context, { kind: 'task' }, expect.any(AbortSignal))
  expect(taskApi.getTask).toHaveBeenCalledWith(context, 'task1', expect.any(AbortSignal))
  expect(screen.getByText('observable outcome')).toBeTruthy()
  expect(screen.getByText('native producer')).toBeTruthy()
  expect(screen.getByText('Changed: description')).toBeTruthy()
  expect(screen.getByText('Task Explorer')).toBeTruthy()
  expect(screen.getAllByText('cargo test')[0].tagName).toBe('CODE')
  expect(screen.getAllByText(/3 calendar days/).length).toBeGreaterThan(0)
  expect(screen.getAllByText('agent-a').length).toBeGreaterThan(0)
 })
 it('pages with the opaque cursor and opens another task', async () => {
  const user = userEvent.setup(); page()
  const catalogue = within(await screen.findByLabelText('Task catalogue'))
  await user.click(await catalogue.findByRole('button', { name: 'Load more' }))
  expect(await catalogue.findByText('Second task')).toBeTruthy()
  expect(taskApi.find).toHaveBeenLastCalledWith(context, { kind: 'task', cursor: 'page-2' }, expect.any(AbortSignal))
  await user.click(catalogue.getByText('Second task'))
  expect(await screen.findByText('A follow-up.')).toBeTruthy()
  expect(screen.getByText('No acceptance criteria recorded.')).toBeTruthy()
 })
 it('sends text, mode and filters to find', async () => {
  const user = userEvent.setup(); page(); await screen.findByRole('heading', { name: 'Specification' })
  await user.click(screen.getByRole('combobox', { name: 'Filter task status' }))
  await user.click(screen.getByRole('option', { name: 'Completed' }))
  await user.type(screen.getByLabelText('Search tasks'), 'publication')
  await user.click(screen.getByRole('combobox', { name: 'Task search mode' }))
  await user.click(screen.getByRole('option', { name: 'Semantic' }))
  await waitFor(() => expect(taskApi.find).toHaveBeenLastCalledWith(context, { kind: 'task', text: 'publication', mode: 'semantic', status: 'completed' }, expect.any(AbortSignal)))
  expect(screen.getByText(/Semantic results become available/)).toBeTruthy()
 })
 it('shows a read error and retries the task', async () => {
  vi.mocked(taskApi.getTask).mockRejectedValueOnce(new TaskReadError(404, 'Task not found'))
  const user = userEvent.setup(); page()
  expect(await screen.findByText('Task not found')).toBeTruthy()
  await user.click(screen.getByRole('button', { name: 'Retry task' }))
  expect(await screen.findByRole('heading', { name: 'Specification' })).toBeTruthy()
 })
 it('exports every task as exact JSON', async () => {
  const large: TaskRecord = { ...first, revision: 18446744073709551615n }
  vi.mocked(taskApi.getTask).mockImplementation(async (_, id) => id === 'task1' ? large : second)
  Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: vi.fn(() => 'blob:tasks') })
  Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: vi.fn() })
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {})
  const user = userEvent.setup(); page(); await screen.findByRole('heading', { name: 'Specification' })
  expect(screen.getByText(/revision 18446744073709551615/)).toBeTruthy()
  await user.click(screen.getByRole('button', { name: 'Export all tasks' }))
  await waitFor(() => expect(URL.createObjectURL).toHaveBeenCalledOnce())
  const text = await readBlob(vi.mocked(URL.createObjectURL).mock.calls[0][0] as Blob)
  expect(text).toContain('"revision": 18446744073709551615')
  expect((parseNativeJson(text) as { tasks: TaskRecord[] }).tasks.map(task => task.id)).toEqual(['task1', 'task2'])
  expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:tasks')
 })
 it('ignores a late dossier after the working copy changes', async () => {
  let resolve!: (value: TaskRecord) => void
  const mirror = { ...context, project_dir: '/mirror' }
  vi.mocked(taskApi.getTask).mockImplementationOnce(() => new Promise(done => { resolve = done })).mockResolvedValue({ ...first, title: 'Current mirror task' })
  page()
  await waitFor(() => expect(taskApi.getTask).toHaveBeenCalledOnce())
  const signal = vi.mocked(taskApi.getTask).mock.calls[0][2]!
  act(() => useTaskWorkspace.setState({ selection: mirror, contexts: [context, mirror] }))
  expect(await screen.findByRole('heading', { name: 'Current mirror task' })).toBeTruthy()
  expect(signal.aborted).toBe(true)
  await act(async () => resolve(first))
  expect(screen.getByRole('heading', { name: 'Current mirror task' })).toBeTruthy()
 })
 it('keeps the selected version when returning from a dossier', async () => {
  const selected = { ...context, project_dir: '/mirror', project_version: 'feature/native' }
  useTaskWorkspace.setState({ selection: selected, contexts: [context, selected], phase: 'ready' })
  const user = userEvent.setup(); page(projectRecordHref('task', 'task1', selected))
  await screen.findByRole('heading', { name: 'Specification' })
  await user.click(within(screen.getByRole('article', { name: 'Task dossier' })).getByRole('button', { name: 'Tasks' }))
  await waitFor(() => {
   const uri = new URL(screen.getByTestId('location').textContent!, 'http://fixture.invalid')
   expect(uri.pathname).toBe('/task/explorer')
   expect(parseNativeJson(uri.searchParams.get('selection') ?? 'null')).toEqual({ project_id: selected.project_id, project_version: selected.project_version })
  })
  expect(screen.queryByRole('article', { name: 'Task dossier' })).toBeNull()
 })
})
