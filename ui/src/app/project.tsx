import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { projectsQuery, useCapabilities } from '@/api/queries'
import type { Project } from '@/api/schemas'
import { storage, store } from '@/lib/utils'

/*
 * The one project context of the app. Every screen reads the chosen project from here; the
 * header switcher and the command palette change it.
 */
type ProjectState = {
  project: Project | undefined
  projects: Project[]
  loading: boolean
  fetching: boolean
  error: Error | null
  retry: () => void
  setProject: (id: string) => void
}

const KEY = 'graphit.project'
const ProjectContext = createContext<ProjectState | null>(null)

export function ProjectProvider({ children }: { children: ReactNode }) {
  const caps = useCapabilities()
  const query = useQuery(projectsQuery(caps.data?.mode))
  const [chosen, setChosen] = useState(() => storage(KEY))
  const projects = useMemo(() => query.data ?? [], [query.data])
  const project = projects.find((p) => p.id === chosen) ?? projects.find((p) => p.current) ?? projects[0]

  const setProject = useCallback((id: string) => {
    store(KEY, id)
    setChosen(id)
  }, [])

  const { refetch } = query
  const value = useMemo<ProjectState>(
    () => ({
      project,
      projects,
      // Without capabilities the list is never asked for: that is their error, not loading.
      loading: caps.isPending || (!caps.isError && query.isPending),
      fetching: caps.isFetching || query.isFetching,
      error: caps.error ?? query.error,
      retry: () => void (caps.isError ? caps.refetch() : refetch()),
      setProject,
    }),
    [project, projects, caps, query.isPending, query.isFetching, query.error, refetch, setProject],
  )
  return <ProjectContext.Provider value={value}>{children}</ProjectContext.Provider>
}

export function useProjectState(): ProjectState {
  const value = useContext(ProjectContext)
  if (!value) throw new Error('useProjectState needs ProjectProvider')
  return value
}

export function useProject(): Project | undefined {
  return useProjectState().project
}
