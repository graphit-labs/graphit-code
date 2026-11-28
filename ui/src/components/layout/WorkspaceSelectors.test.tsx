import "@/test/contextControls"
import { WorkspaceRefreshProvider } from "./WorkspaceRefreshProvider"
import { act, render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { Link, MemoryRouter, Route, Routes } from 'react-router-dom'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useAppStore } from '@/store/appStore'
import type { Project } from '@/api/projects'
import { AppShell } from './AppShell'
import { WorkspaceSelectors } from './WorkspaceSelectors'

vi.mock('@/api/projectVersions', () => ({ projectVersionsApi: { list: vi.fn(async () => ({
  remote: false, git: true, default: 'main', current: 'main',
  versions: [{ name: 'main', default: true, current: true, checkouts: ['/platform'], in_git: true, sources: ['checkout'] }],
})) } }))
const project = (id: string, name: string, dir: string): Project => ({ id, name, dir, version: 'main', current: false, index_state: 'ready' })
const originalLoadProjects = useAppStore.getState().loadProjects
beforeEach(() => {
  useAppStore.setState({
    projectsError: '', projects: [project('p1', 'Platform', '/platform'), project('p2', 'Service', '/service')],
    activeProjectDir: '/platform', projectName: 'Platform', activeProjectId: 'p1', projectsLoaded: true, loadProjects: originalLoadProjects,
  })
})

describe('Global working context', () => {
  it('owns the project selector once and keeps the selection across operations routes', async () => {
    const user = userEvent.setup()
    render(<MemoryRouter initialEntries={['/system/daemon']}><AppShell>
      <Routes>
        <Route path="/system/daemon" element={<Link to="/system/dream">Open operations</Link>} />
        <Route path="/system/dream" element={<Link to="/system/daemon">Return to operations</Link>} />
      </Routes>
    </AppShell></MemoryRouter>)
    const header = screen.getByRole('banner', { name: 'Workspace header' })
    expect(screen.getAllByRole('combobox', { name: 'Project' })).toHaveLength(1)
    const selector = within(header).getByRole('combobox', { name: 'Project' })
    await user.click(selector)
    await user.click(screen.getByRole('option', { name: 'Service' }))
    expect(useAppStore.getState()).toMatchObject({ activeProjectId: 'p2', activeProjectDir: '/service' })
    await user.click(screen.getByRole('link', { name: 'Open operations' }))
    expect(selector.textContent).toContain('Service')
    const persisted = JSON.parse(localStorage.getItem('graphit-app-state')!).state
    expect(persisted.activeProjectId).toBe('p2')
    expect(persisted).not.toHaveProperty('activeProjectDir')
  })

  it('shows loading and empty states and refreshes the catalogue', async () => {
    const user = userEvent.setup()
    const loadProjects = vi.fn(async () => { useAppStore.setState({ projectsLoaded: true }) })
    useAppStore.setState({ projects: [], activeProjectDir: '', projectsLoaded: false, loadProjects })
    render(<MemoryRouter><WorkspaceRefreshProvider><WorkspaceSelectors /></WorkspaceRefreshProvider></MemoryRouter>)
    const selector = screen.getByRole('combobox', { name: 'Project' }) as HTMLSelectElement
    expect(selector.disabled).toBe(true)
    expect(selector.textContent).toContain('Loading projects')
    await user.click(screen.getByRole('button', { name: 'Refresh' }))
    expect(loadProjects).toHaveBeenCalledOnce()
    expect(selector.textContent).toContain('No projects available')
  })

  it('disambiguates duplicate names by directory and marks a missing selection', async () => {
    const user = userEvent.setup()
    useAppStore.setState({ projects: [project('p1', 'Platform', '/platform'), project('p2', 'Platform', '/other')] })
    render(<MemoryRouter><WorkspaceRefreshProvider><WorkspaceSelectors /></WorkspaceRefreshProvider></MemoryRouter>)
    await user.click(screen.getByRole('combobox', { name: 'Project' }))
    expect(screen.getByRole('listbox').textContent).toContain('/platform')
    expect(screen.getByRole('listbox').textContent).toContain('/other')
    await user.keyboard('{Escape}')
    act(() => useAppStore.setState({ activeProjectDir: '/missing', projectName: 'Missing' }))
    expect(screen.getByRole('combobox', { name: 'Project' }).textContent).toContain('Missing (unavailable)')
  })
})
