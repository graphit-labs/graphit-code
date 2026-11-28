import { describe, test, expect, vi, beforeEach } from 'vitest'
import { useAppStore } from './appStore'
import { projectsApi, type Project } from '@/api/projects'

vi.mock('@/api/projects', () => ({ projectsApi: { list: vi.fn() } }))
const platform: Project = { id: 'p1', name: 'Platform', dir: '/work/platform', version: 'main', current: false, index_state: 'ready' }
const service: Project = { id: 'p2', name: 'Service', dir: '/work/service', version: 'feature', current: true, index_state: 'indexing' }

describe('appStore', () => {
  beforeEach(() => {
    vi.resetAllMocks()
    useAppStore.setState({
      typeFilter: 'all', projectFilter: 'all', search: '', activeAgent: '', activeContextId: null,
      projects: [], activeProjectDir: '', activeProjectId: '', projectName: '', projectVersions: {}, activeProjectVersion: '',
      projectsLoaded: false, projectsError: '',
    })
    while (useAppStore.getState().activeRequests > 0) useAppStore.getState().decrementLoading()
  })

  test('basic setters and filters', () => {
    const store = useAppStore.getState()

    store.setTypeFilter('skill')
    expect(useAppStore.getState().typeFilter).toBe('skill')

    store.setProjectFilter('my-proj')
    expect(useAppStore.getState().projectFilter).toBe('my-proj')

    store.setSearch('hello')
    expect(useAppStore.getState().search).toBe('hello')

    store.setActiveAgent('cursor')
    expect(useAppStore.getState().activeAgent).toBe('cursor')

    store.setActiveProjectId('proj-123')
    expect(useAppStore.getState().activeProjectId).toBe('proj-123')

    store.setActiveContextId('ctx-abc')
    expect(useAppStore.getState().activeContextId).toBe('ctx-abc')

    store.setProjectName('My Project')
    expect(useAppStore.getState().projectName).toBe('My Project')
  })

  test('loading request counters and document classes', () => {
    const store = useAppStore.getState()
    expect(store.isGlobalLoading).toBe(false)
    expect(store.activeRequests).toBe(0)
    expect(document.body.classList.contains('is-global-loading')).toBe(false)

    store.incrementLoading()
    expect(useAppStore.getState().isGlobalLoading).toBe(true)
    expect(useAppStore.getState().activeRequests).toBe(1)
    expect(document.body.classList.contains('is-global-loading')).toBe(true)

    store.incrementLoading()
    expect(useAppStore.getState().activeRequests).toBe(2)
    expect(document.body.classList.contains('is-global-loading')).toBe(true)

    store.decrementLoading()
    expect(useAppStore.getState().isGlobalLoading).toBe(true)
    expect(useAppStore.getState().activeRequests).toBe(1)
    expect(document.body.classList.contains('is-global-loading')).toBe(true)

    store.decrementLoading()
    expect(useAppStore.getState().isGlobalLoading).toBe(false)
    expect(useAppStore.getState().activeRequests).toBe(0)
    expect(document.body.classList.contains('is-global-loading')).toBe(false)

    store.decrementLoading()
    expect(useAppStore.getState().activeRequests).toBe(0)
  })

  test('loadProjects selects the server current project on first load', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([platform, service])
    await useAppStore.getState().loadProjects()
    const state = useAppStore.getState()
    expect(state.projectsLoaded).toBe(true)
    expect(state.projects).toEqual([platform, service])
    expect(state).toMatchObject({ activeProjectDir: service.dir, activeProjectId: service.id, projectName: 'Service' })
  })

  test('loadProjects keeps the active checkout and clears one that disappeared', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([platform, service])
    useAppStore.setState({ activeProjectDir: platform.dir })
    await useAppStore.getState().loadProjects()
    expect(useAppStore.getState().activeProjectDir).toBe(platform.dir)
    vi.mocked(projectsApi.list).mockResolvedValue([{ ...platform, dir: '/elsewhere' }])
    useAppStore.setState({ activeProjectDir: '/gone', activeProjectId: 'missing' })
    await useAppStore.getState().loadProjects()
    expect(useAppStore.getState()).toMatchObject({ activeProjectDir: '', activeProjectId: '', projectName: '' })
  })

  test('loadProjects reports a failure', async () => {
    vi.mocked(projectsApi.list).mockRejectedValue(new Error('HTTP 503'))
    await useAppStore.getState().loadProjects()
    expect(useAppStore.getState()).toMatchObject({ projectsLoaded: true, projectsError: 'HTTP 503' })
  })

  test('remembers a version per project across switches', () => {
    useAppStore.setState({ projects: [platform, service] })
    useAppStore.getState().switchProject(platform.dir)
    useAppStore.getState().setProjectVersion('feature/x')
    useAppStore.getState().switchProject(service.dir)
    expect(useAppStore.getState().activeProjectVersion).toBe('')
    useAppStore.getState().switchProject(platform.dir)
    expect(useAppStore.getState().activeProjectVersion).toBe('feature/x')
    useAppStore.getState().setProjectVersion('')
    expect(useAppStore.getState().projectVersions[platform.id]).toBeUndefined()
  })
})
