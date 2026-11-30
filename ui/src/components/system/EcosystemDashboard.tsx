import { useCallback, useEffect, useState } from 'react'
import { useLocation, useNavigate } from 'react-router-dom'
import { FactList, WorkBadge, WorkEmpty, WorkHeader, WorkNotice, WorkPage, WorkSearch, WorkSection } from '@/components/shared/EngineeringUI'
import { LoadingSpinner } from '@/components/shared/LoadingSpinner'
import { usePageRefresh } from '@/components/layout/WorkspaceRefresh'
import { isCheckout, projectsApi, type Project, type ProjectRow } from '@/api/projects'
import { encodeProjectLocator } from '@/api/nativeRecordNavigation'
import { taskContextKey, useTaskWorkspace } from '@/components/task/taskWorkspaceState'
import { useAppStore } from '@/store/appStore'
import { showToast } from '@/hooks/useToast'

export default function EcosystemDashboard() {
  const { activeProjectDir, switchProject } = useAppStore()
  const { contexts, selection, select } = useTaskWorkspace()
  const navigate = useNavigate(), location = useLocation()
  const [projects, setProjects] = useState<ProjectRow[] | null>(null)
  const [error, setError] = useState('')
  const [query, setQuery] = useState('')
  const [inspected, setInspected] = useState('')
  const refresh = useCallback(async () => {
    setError('')
    try { setProjects(await projectsApi.list()) }
    catch (cause) { setError(cause instanceof Error ? cause.message : 'Unable to read projects.') }
  }, [])
  useEffect(() => { let active = true; queueMicrotask(() => { if (active) void refresh() }); return () => { active = false } }, [refresh])
  usePageRefresh(refresh)
  const activeDir = selection?.project_dir ?? activeProjectDir
  const text = query.trim().toLowerCase()
  const visible = (projects ?? []).filter(project => !text || [project.name, project.id, project.dir, project.version].some(value => value?.toLowerCase().includes(text)))
  const key = (project: ProjectRow) => project.dir ?? project.id
  const shown = (projects ?? []).find(project => key(project) === inspected) ?? (projects ?? []).find(project => project.dir === activeDir)
  const shownDir = shown?.dir ?? null
  const choose = (project: Project) => {
    switchProject(project.dir)
    const context = contexts.find(candidate => candidate.project_id === project.id && candidate.project_dir === project.dir)
    if (!context) return
    select(taskContextKey(context))
    const params = new URLSearchParams(location.search)
    params.set('selection', encodeProjectLocator(context))
    navigate(location.pathname + '?' + params, { replace: true })
  }
  const copyPath = async (dir: string) => {
    try { await navigator.clipboard.writeText(dir); showToast('Path copied to clipboard', 'success') }
    catch { showToast('Unable to copy the project path', 'error') }
  }
  return <WorkPage>
    <WorkHeader title="Project ecosystem" description="Registered projects on this machine, their checkout and index state." />
    <div className="work-toolbar">
      <WorkSearch label="Search projects" value={query} onChange={setQuery} placeholder="Search projects, IDs or paths" />
      <small>{visible.length} projects</small>
    </div>
    {error && <WorkNotice title="Unable to read projects" tone="error">{error}<button className="work-button" onClick={() => void refresh()}>Retry</button></WorkNotice>}
    {!projects ? !error && <LoadingSpinner label="Loading projects…" /> : <div className="ecosystem-layout">
      <section className="work-table-wrap" aria-label="Project directory">
        <table className="work-table">
          <thead><tr><th>Project</th><th>Version</th><th>Index</th><th>Context</th></tr></thead>
          <tbody>{visible.map(project => <tr key={key(project)} className={shown && key(shown) === key(project) ? 'selected' : ''}>
            <td><button className="record-title" onClick={() => setInspected(key(project))}>{project.name}</button><small><code>{project.id}</code> · {project.dir ?? 'No local checkout'}</small></td>
            <td>{project.version}</td>
            <td>{project.index_state}</td>
            <td>{project.dir !== null && project.dir === activeDir ? <WorkBadge tone="success">Active</WorkBadge> : project.current ? <WorkBadge>Current</WorkBadge> : <span>Available</span>}</td>
          </tr>)}</tbody>
        </table>
        {!visible.length && <WorkEmpty title={projects.length ? 'No projects match' : 'No registered projects'} />}
      </section>
      <aside className="work-panel" aria-label="Project dossier">
        {shown ? <WorkSection title={shown.name}>
          <FactList items={[['Project ID', <code>{shown.id}</code>], ['Directory', shown.dir ?? 'No local checkout'], ['Version', shown.version ?? '—'], ['Index', shown.index_state]]} />
          <div className="work-actions mt-5">
            {isCheckout(shown) && shown.dir !== activeDir && <button className="work-button primary" onClick={() => choose(shown)}>Use project</button>}
            {shownDir !== null && <button className="work-button" onClick={() => void copyPath(shownDir)}>Copy path</button>}
          </div>
        </WorkSection> : <WorkEmpty title="Inspect a project">Choose a project to see its checkout and index state.</WorkEmpty>}
      </aside>
    </div>}
  </WorkPage>
}
