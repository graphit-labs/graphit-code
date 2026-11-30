import '@/test/contextControls'
import { cleanup, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter, useLocation } from 'react-router-dom'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { projectsApi, type Project, type ProjectRow } from '@/api/projects'
import { parseNativeJson } from '@/api/nativeJson'
import { useAppStore } from '@/store/appStore'
import { useTaskWorkspace } from '@/components/task/taskWorkspaceState'
import EcosystemDashboard from './EcosystemDashboard'

vi.mock('@/api/projects', async importOriginal => ({ ...await importOriginal<typeof import('@/api/projects')>(), projectsApi: { list: vi.fn() } }))
const platform: Project = { id: 'p1', name: 'Platform', dir: '/work/platform', version: 'main', current: true, index_state: 'ready' }
const service: Project = { id: 'p2', name: 'Service', dir: '/work/service', version: 'feature', current: false, index_state: 'indexing' }
const serviceContext = { project_id: 'p2', project_dir: '/work/service', project_version: 'feature' }
function Location() { return <output data-testid="location">{useLocation().search}</output> }
function page() { return render(<MemoryRouter initialEntries={['/system/ecosystem']}><Location /><EcosystemDashboard /></MemoryRouter>) }
afterEach(cleanup)
beforeEach(() => {
  vi.resetAllMocks()
  vi.mocked(projectsApi.list).mockResolvedValue([platform, service])
  useAppStore.setState({ projects: [platform, service], activeProjectDir: platform.dir, activeProjectId: platform.id })
  useTaskWorkspace.setState({ module: 'now', contexts: [serviceContext], selection: null, phase: 'ready' })
})

describe('Project ecosystem', () => {
  it('lists projects from GET /api/projects with their version and index state', async () => {
    page()
    const directory = await screen.findByRole('region', { name: 'Project directory' })
    expect(within(directory).getAllByRole('row')).toHaveLength(3)
    expect(within(directory).getByText('indexing')).toBeTruthy()
    expect(within(directory).getByText('Active')).toBeTruthy()
    expect(projectsApi.list).toHaveBeenCalledOnce()
  })

  it('switches the working project and its native selection', async () => {
    const user = userEvent.setup(); page()
    await user.click(await screen.findByRole('button', { name: 'Service' }))
    await user.click(screen.getByRole('button', { name: 'Use project' }))
    expect(useAppStore.getState()).toMatchObject({ activeProjectDir: service.dir, activeProjectId: service.id })
    expect(useTaskWorkspace.getState().selection).toEqual(serviceContext)
    const search = new URLSearchParams(screen.getByTestId('location').textContent!)
    expect(parseNativeJson(search.get('selection')!)).toEqual({ project_id: 'p2', project_version: 'feature' })
  })

  it('filters by text and retries a failed read', async () => {
    vi.mocked(projectsApi.list).mockRejectedValueOnce(new Error('HTTP 503'))
    const user = userEvent.setup(); page()
    expect(await screen.findByText('HTTP 503')).toBeTruthy()
    await user.click(screen.getByRole('button', { name: 'Retry' }))
    await screen.findByRole('region', { name: 'Project directory' })
    await user.type(screen.getByLabelText('Search projects'), 'service')
    expect(within(screen.getByRole('region', { name: 'Project directory' })).getAllByRole('row')).toHaveLength(2)
  })

  it('lists an offline project without a checkout and offers no checkout actions', async () => {
    const offline: ProjectRow = { id: 'p3', name: 'Archive', dir: null, version: null, current: false, index_state: 'offline' }
    vi.mocked(projectsApi.list).mockResolvedValue([platform, offline])
    const user = userEvent.setup(); page()
    await user.type(await screen.findByLabelText('Search projects'), 'archive')
    const directory = screen.getByRole('region', { name: 'Project directory' })
    expect(within(directory).getAllByRole('row')).toHaveLength(2)
    await user.click(within(directory).getByRole('button', { name: 'Archive' }))
    const dossier = screen.getByRole('complementary', { name: 'Project dossier' })
    expect(within(dossier).getAllByText('No local checkout').length).toBeGreaterThan(0)
    expect(within(dossier).queryByRole('button', { name: 'Use project' })).toBeNull()
    expect(within(dossier).queryByRole('button', { name: 'Copy path' })).toBeNull()
  })
})
