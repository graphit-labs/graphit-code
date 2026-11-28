import { render, screen } from '@testing-library/react'
import { MemoryRouter } from 'react-router-dom'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { TaskContext } from '@/api/task'
import { nativeRecordRead } from '@/api/nativeRecordRead'
import { useTaskWorkspace } from '@/components/task/taskWorkspaceState'
import DreamDashboard from './DreamDashboard'

vi.mock('@/api/nativeRecordRead', async original => ({ ...await original<typeof import('@/api/nativeRecordRead')>(), nativeRecordRead: vi.fn() }))

const selection: TaskContext = { project_dir: '/project-a', project_id: 'project-a', project_version: 'main' }

describe('Dream dashboard', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    useTaskWorkspace.setState({ selection })
  })

  it('reads the local status route for the selected checkout', async () => {
    vi.mocked(nativeRecordRead).mockResolvedValue({ enabled: true, worker_attached: true, idle_timeout_seconds: 3600, max_duration_seconds: 120 })
    render(<DreamDashboard />, { wrapper: MemoryRouter })
    expect(await screen.findByText('Attached to this checkout')).toBeTruthy()
    expect(screen.getByText('1 h')).toBeTruthy()
    expect(screen.getByText('2 min')).toBeTruthy()
    expect(nativeRecordRead).toHaveBeenCalledWith('/dream/local/status', { selection }, expect.any(AbortSignal))
  })

  it('shows a request error when status is unavailable', async () => {
    vi.mocked(nativeRecordRead).mockRejectedValue(new Error('connection failed'))
    render(<DreamDashboard />, { wrapper: MemoryRouter })
    expect(await screen.findByText('Dream status unavailable')).toBeTruthy()
    expect(screen.getByText('connection failed')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Retry status' })).toBeTruthy()
  })
})
