import '@/test/contextControls'
import { cleanup, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { taskApi } from '@/api/task'
import { useTaskWorkspace } from './taskWorkspaceState'
import { useAppStore } from '@/store/appStore'
import SessionExplorerPage from './SessionExplorerPage'
import { context, session, sessionHead } from './task.test-fixtures'
vi.mock('@/api/task', async importOriginal => ({ ...await importOriginal<typeof import('@/api/task')>(), taskApi: { contexts: vi.fn(), sessionHeads: vi.fn(), getSession: vi.fn() } }))
vi.mock('@/components/shared/RecordReferences', () => ({ RecordReferences: () => <h3>Record links</h3> }))
function Location() { return <output data-testid="location">{useLocation().pathname}</output> }
function page() { return render(<MemoryRouter initialEntries={['/task/sessions']}><Routes><Route path="/task/sessions/:sessionId?" element={<SessionExplorerPage />} /><Route path="/task/explorer/:id?" element={<Location />} /></Routes></MemoryRouter>) }
afterEach(() => cleanup())
beforeEach(() => {
 vi.resetAllMocks()
 useAppStore.setState({ apiBase: '/api', webIdentity: { state: 'authenticated', provider: 'test', subject: 'first' } })
 useTaskWorkspace.setState({ selection: context, contexts: [context], phase: 'ready', error: '' })
 vi.mocked(taskApi.sessionHeads).mockResolvedValue({ items: [sessionHead, { ...sessionHead, id: 'session2', title: 'Completed session', status: 'completed' }] })
 vi.mocked(taskApi.getSession).mockResolvedValue(session)
})
describe('Session Explorer', () => {
 it('shows the request, linked tasks and history from one read', async () => {
  const user = userEvent.setup(); page(); await screen.findByRole('heading', { name: 'Request' })
  expect(taskApi.sessionHeads).toHaveBeenCalledWith(context, expect.any(AbortSignal))
  expect(taskApi.getSession).toHaveBeenCalledWith(context, 'session1', expect.any(AbortSignal))
  expect(screen.getAllByText('native UI').length).toBeGreaterThan(0)
  expect(screen.getAllByText('actual producer').length).toBeGreaterThan(0)
  expect(screen.getByText('Changed: strategy')).toBeTruthy()
  await user.click(screen.getByRole('link', { name: 'Second task' }))
  expect(screen.getByTestId('location').textContent).toBe('/task/explorer/task2')
 })
 it('renders exact native counts with a bounded progress percentage', async () => {
  vi.mocked(taskApi.sessionHeads).mockResolvedValue({ items: [{ ...sessionHead, completed_tasks: 18446744073709551614n, total_tasks: 18446744073709551615n }] })
  page(); await screen.findByRole('heading', { name: 'Request' })
  const progress = screen.getByRole('progressbar')
  expect(progress.getAttribute('aria-valuetext')).toBe('18446744073709551614 of 18446744073709551615 complete')
  expect(Number(progress.getAttribute('aria-valuenow'))).toBeLessThanOrEqual(100)
 })
 it('filters loaded sessions by title and status', async () => {
  const user = userEvent.setup(); page(); await screen.findByRole('heading', { name: 'Request' })
  const catalogue = within(screen.getByLabelText('Session catalogue'))
  await user.click(screen.getByRole('button', { name: 'Active only' }))
  expect(catalogue.queryByText('Completed session')).toBeNull()
  await user.click(screen.getByRole('button', { name: 'Active only' }))
  await user.type(screen.getByLabelText('Search session titles'), 'completed')
  expect(catalogue.getByText('Completed session')).toBeTruthy()
  expect(catalogue.queryByText('First session')).toBeNull()
 })
 it('exports the session as JSON', async () => {
  Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: vi.fn(() => 'blob:session') })
  Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: vi.fn() })
  let filename = ''
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { filename = this.download })
  const user = userEvent.setup(); page(); await screen.findByRole('heading', { name: 'Request' })
  await user.click(screen.getByRole('button', { name: 'Export JSON' }))
  expect(filename).toBe('session1.json')
  expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:session')
 })
 it('shows a read error and retries', async () => {
  vi.mocked(taskApi.sessionHeads).mockRejectedValueOnce(new Error('HTTP 503'))
  const user = userEvent.setup(); page()
  expect(await screen.findByText('HTTP 503')).toBeTruthy()
  await user.click(screen.getByRole('button', { name: 'Retry' }))
  expect(await screen.findByRole('heading', { name: 'Request' })).toBeTruthy()
 })
})
