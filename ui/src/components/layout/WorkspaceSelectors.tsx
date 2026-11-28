import { RefreshCw } from 'lucide-react';
import { ContextSelect } from './ContextSelect';
import { useAppStore } from '@/store/appStore';
import { useWorkspaceRefresh } from './WorkspaceRefresh';

/** The only global project control. Mounted once by AppShell. */
export function WorkspaceSelectors() {
  const { projects, activeProjectDir, projectName, projectsLoaded, switchProject } = useAppStore();
  const refresh = useWorkspaceRefresh();
  const active = projects.find(project => project.dir === activeProjectDir);
  const projectDisplay = !projectsLoaded ? 'Loading projects…' : active ? active.name
    : activeProjectDir ? `${projectName || activeProjectDir} (unavailable)` : projects.length ? 'Select project' : 'No projects available';
  return <div className="workspace-selectors" role="group" aria-label="Working context">
    <ContextSelect label="Project" value={active?.dir ?? ''} display={projectDisplay}
      groups={[['workspace', 'Workspace']]}
      options={projects.map(project => ({ value: project.dir, label: project.name, group: 'workspace', detail: project.dir }))}
      disabled={!projectsLoaded || !projects.length} onChange={switchProject} />
    <button className="context-refresh" type="button" onClick={() => void refresh?.refresh()}
      disabled={!refresh || refresh.refreshing} aria-label="Refresh" title="Refresh page and working context" aria-busy={refresh?.refreshing || false}>
      <RefreshCw size={17} className={refresh?.refreshing ? 'animate-spin' : ''} aria-hidden="true" />
    </button>
    {refresh?.error && <div className="workspace-refresh-error" role="alert">{refresh.error}</div>}
  </div>;
}
