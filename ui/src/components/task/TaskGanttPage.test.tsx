import '@/test/contextControls'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { taskApi } from '@/api/task'
import { useTaskWorkspace } from './taskWorkspaceState'
import TaskGanttPage from './TaskGanttPage'
import { context, first, second, summary } from './task.test-fixtures'
vi.mock('@/api/task', async importOriginal => ({ ...await importOriginal<typeof import('@/api/task')>(), taskApi: { contexts: vi.fn(), find: vi.fn(), getTask: vi.fn() } }))
beforeEach(() => {
 vi.resetAllMocks(); useTaskWorkspace.setState({ selection: context, contexts: [context], phase: 'ready', error: '' })
 vi.mocked(taskApi.find).mockImplementation(async (_, input) => input.cursor ? { items: [summary(second)] } : { items: [summary(first)], cursor: 'page-2' })
})
function Location() { return <output>{useLocation().pathname}</output> }
function page() { return render(<MemoryRouter><Routes><Route path="/" element={<TaskGanttPage />} /><Route path="/task/explorer/:id" element={<Location />} /></Routes></MemoryRouter>) }
afterEach(() => cleanup())
describe('Task Gantt', () => {
 it('shows dates, pages undated tasks and opens a task without reading records', async () => {
  const user = userEvent.setup(); page()
  expect(await screen.findByText('3 days inclusive')).toBeTruthy()
  await user.click(screen.getByRole('button', { name: 'Load more' }))
  expect(await screen.findByRole('region', { name: 'Without dates' })).toBeTruthy()
  expect(screen.getByText('2 tasks in loaded pages')).toBeTruthy()
  await user.click(screen.getByRole('button', { name: 'Second task' }))
  expect(screen.getByText('/task/explorer/task2')).toBeTruthy()
  expect(taskApi.getTask).not.toHaveBeenCalled()
 })
 it('renders malformed calendar data as errors and keeps valid rows', async () => {
  vi.mocked(taskApi.find).mockResolvedValue({ items: [summary(first), { ...summary(second), schedule: { start_date: '2023-02-29' } }] })
  page()
  expect(await screen.findByRole('alert')).toBeTruthy()
  expect(screen.getByRole('region', { name: 'Invalid task dates' })).toBeTruthy()
  expect(screen.getByText('3 days inclusive')).toBeTruthy()
 })
 it('sends blocker and flag filters to the server and restarts paging', async () => {
  const user = userEvent.setup(); page()
  await screen.findByText('3 days inclusive')
  await user.click(screen.getByRole('combobox', { name: 'Filter task blockers' }))
  await user.click(screen.getByRole('option', { name: 'Blocked open tasks' }))
  await user.click(screen.getByRole('combobox', { name: 'Filter task flags' }))
  await user.click(screen.getByRole('option', { name: 'Not flagged' }))
  await waitFor(() => expect(taskApi.find).toHaveBeenLastCalledWith(context, { kind: 'task', flagged: false, blocked: true }, expect.any(AbortSignal)))
 })
 it('shows a denial and retries', async () => {
  vi.mocked(taskApi.find).mockRejectedValueOnce(new Error('HTTP 403'))
  const user = userEvent.setup(); page()
  expect(await screen.findByText('HTTP 403')).toBeTruthy()
  await user.click(screen.getByRole('button', { name: 'Retry' }))
  expect(await screen.findByText('3 days inclusive')).toBeTruthy()
 })
})
