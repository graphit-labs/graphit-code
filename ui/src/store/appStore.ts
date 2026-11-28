import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { getAppMode, getApiBase } from '@/lib/utils'
import { projectsApi, type Project } from '@/api/projects'

export type WebIdentity = { state: 'loading' | 'unavailable' } | { state: 'anonymous'; local?: boolean; provider?: string } | { state: 'authenticated'; provider: string; subject: string }

interface AppState {
  apiBase: string
  appMode: 'hub' | 'ast' | 'unified'
  webMode: boolean
  webUser: string
  webIdentity: WebIdentity
  setWebIdentity: (identity: WebIdentity) => void
  typeFilter: string
  projectFilter: string
  search: string
  activeAgent: string
  activeProjectId: string
  activeContextId: string | null
  projects: Project[]
  activeProjectDir: string
  /** The selected version of the active project; "" is the checkout's version. */
  activeProjectVersion: string
  /** Preferred version by project id. */
  projectVersions: Record<string, string>
  projectName: string
  projectsLoaded: boolean
  projectsError: string
  setTypeFilter: (v: string) => void
  setProjectFilter: (v: string) => void
  setSearch: (v: string) => void
  setActiveAgent: (v: string) => void
  setActiveProjectId: (v: string) => void
  setActiveContextId: (v: string | null) => void
  setProjectName: (v: string) => void
  loadProjects: () => Promise<void>
  switchProject: (dir: string) => void
  setProjectVersion: (version: string) => void
  isGlobalLoading: boolean
  activeRequests: number
  incrementLoading: () => void
  decrementLoading: () => void
}

export const useAppStore = create<AppState>()(
  persist(
    (set, get) => ({
      apiBase: getApiBase(), appMode: getAppMode(), webMode: !!window.__WEB_MODE__, webUser: window.__WEB_USER__ ?? '',
      webIdentity: { state: 'loading' }, setWebIdentity: (webIdentity) => set({ webIdentity }),
      typeFilter: 'all', projectFilter: 'all', search: '', activeAgent: '', activeProjectId: '', activeContextId: null,
      projects: [], activeProjectDir: '', activeProjectVersion: '', projectVersions: {},
      projectName: window.__PROJECT_NAME__ ?? '', projectsLoaded: false, projectsError: '',
      isGlobalLoading: false, activeRequests: 0,

      setTypeFilter: (typeFilter) => set({ typeFilter }),
      setProjectFilter: (projectFilter) => set({ projectFilter }),
      setSearch: (search) => set({ search }),
      setActiveAgent: (activeAgent) => set({ activeAgent }),
      setActiveProjectId: (activeProjectId) => set({ activeProjectId }),
      setActiveContextId: (activeContextId) => set({ activeContextId }),
      setProjectName: (projectName) => set({ projectName }),

      incrementLoading: () => set((state) => {
        const activeRequests = state.activeRequests + 1
        if (activeRequests === 1) document.body.classList.add('is-global-loading')
        return { activeRequests, isGlobalLoading: true }
      }),
      decrementLoading: () => set((state) => {
        const activeRequests = Math.max(0, state.activeRequests - 1)
        if (activeRequests === 0) document.body.classList.remove('is-global-loading')
        return { activeRequests, isGlobalLoading: activeRequests > 0 }
      }),

      loadProjects: async () => {
        set({ projectsError: '' })
        let projects: Project[]
        try { projects = await projectsApi.list() }
        catch (error) {
          set({ projectsLoaded: true, projectsError: error instanceof Error ? error.message : 'Projects are unavailable.' })
          return
        }
        const { activeProjectDir, activeProjectId } = get()
        const selected = projects.find(project => project.dir === activeProjectDir)
          ?? projects.find(project => project.id === activeProjectId && project.current)
          ?? projects.find(project => project.id === activeProjectId)
          ?? projects.find(project => project.current)
        set({ projects, projectsLoaded: true })
        if (selected) get().switchProject(selected.dir)
        else set({ activeProjectDir: '', activeProjectId: '', projectName: '', activeProjectVersion: '' })
      },

      switchProject: (dir: string) => {
        const project = get().projects.find((candidate) => candidate.dir === dir)
        set({
          activeProjectDir: dir, activeProjectId: project?.id ?? '', projectName: project?.name ?? (dir.split('/').pop() || ''),
          activeContextId: get().activeProjectDir === dir ? get().activeContextId : null,
          activeProjectVersion: project ? get().projectVersions[project.id] ?? '' : '',
        })
      },

      setProjectVersion: (version: string) => {
        set((state) => {
          if (!state.activeProjectId) return { activeProjectVersion: version }
          const projectVersions = { ...state.projectVersions }
          if (version) projectVersions[state.activeProjectId] = version
          else delete projectVersions[state.activeProjectId]
          return { activeProjectVersion: version, projectVersions }
        })
      },
    }),
    {
      name: 'graphit-app-state',
      version: 1,
      partialize: (s) => ({
        typeFilter: s.typeFilter, projectFilter: s.projectFilter, activeAgent: s.activeAgent,
        activeContextId: s.activeContextId, activeProjectId: s.activeProjectId, projectVersions: s.projectVersions,
      }),
    },
  ),
)
