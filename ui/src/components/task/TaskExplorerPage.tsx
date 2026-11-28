import { projectReferenceBinding } from '@/api/nativeRecordReferences'
import { referenceDestinationError } from '@/api/nativeReferenceNavigation'
import { useCallback, useEffect, useRef, useState, type Ref } from 'react'
import { Link, useLocation, useNavigate, useParams } from 'react-router-dom'
import { Download } from 'lucide-react'
import { taskApi, type TaskContext, type TaskRecord, type TaskStatus, type TaskSearchMode } from '@/api/task'
import { downloadNativeJson, nativeTimestamp as timestamp } from '@/api/nativeJson'
import { encodeProjectLocator, projectRecordHref } from '@/api/nativeRecordNavigation'
import { WorkPage, WorkHeader, WorkSection, WorkNotice, WorkEmpty, WorkStatusBadge, FactList } from '@/components/shared/EngineeringUI'
import { RecordReferences } from '@/components/shared/RecordReferences'
import { LoadingSpinner } from '@/components/shared/LoadingSpinner'
import { MarkdownContent } from '@/components/wiki/WikiMarkdown'
import { refreshAll, usePageRefresh } from '@/components/layout/WorkspaceRefresh'
import { invalidateTaskWorkspace } from './taskWorkspaceState'
import { TaskModeToggle } from './TaskModeToggle'
import { TaskFilters } from './TaskFilters'
import { useTaskCatalogue } from './useTaskCatalogue'
import { TaskWorkspaceNotice } from './TaskWorkspace'
import { scheduleLabel } from './taskTimelineDates'
import { LatestProgress, RecordComments, RecordHistory } from './RecordActivity'
import { useDossierFocus } from './useDossierFocus'

const rich = (content: string) => <MarkdownContent content={content} />
function Dossier({ task, selection, onBack, dossierRef }: { task: TaskRecord; selection: TaskContext; onBack: () => void; dossierRef: Ref<HTMLElement> }) {
 const location = useLocation()
 const binding = projectReferenceBinding(selection, 'task', task.id)
 const destinationError = referenceDestinationError(location.search, binding, true)
 if (destinationError) return <WorkNotice title="Reference destination unavailable" tone="error">{destinationError}</WorkNotice>
 return <article ref={dossierRef} className="work-dossier" aria-label="Task dossier">
 <header className="dossier-header"><div><div className="dossier-status"><WorkStatusBadge status={task.status} /><span>Priority {task.priority}</span>{task.flagged && <span>Flagged</span>}<Link className="work-badge" title="Open linked session" to={projectRecordHref('session', task.session_id, selection)}>Session</Link></div><h2>{task.title}</h2><small><code>{task.id}</code> / revision {String(task.revision)} / {task.task_type}</small></div><div className="work-actions"><button className="work-button" onClick={onBack}>Tasks</button><button className="work-button" onClick={() => downloadNativeJson(task, task.id + '.json')}><Download size={15} />Export JSON</button></div></header>
 <p className="work-panel">Commit: {task.commit ? <code className="break-all">{task.commit}</code> : <span>No commit associated</span>}</p>
 <nav className="dossier-nav" aria-label="Task record sections"><a href="#task-acceptance">Acceptance</a><a href="#task-scope">Specification</a><a href="#task-comments">Comments</a><a href="#task-history">History</a></nav>
 <div className="dossier-layout"><div className="dossier-content">
 <LatestProgress progress={task.progress} />
 <WorkSection title="Schedule"><p>{scheduleLabel(task.schedule)}</p></WorkSection>
 <WorkSection id="task-acceptance" title="Acceptance">{task.acceptance.length ? <ul className="evidence-list">{task.acceptance.map((text, index) => <li key={index}>{rich(text)}</li>)}</ul> : <p>No acceptance criteria recorded.</p>}</WorkSection>
 <WorkSection id="task-scope" title="Specification">{rich(task.description ?? '')}</WorkSection>
 {task.depends_on.length > 0 && <WorkSection title="Dependencies"><ul>{task.depends_on.map(id => <li key={id}><Link to={projectRecordHref('task', id, selection)}>{id}</Link></li>)}</ul></WorkSection>}
 <RecordComments id="task-comments" comments={task.comments} />
 <RecordHistory id="task-history" history={task.history} />
 </div><aside className="dossier-context"><h3>Accountability</h3><FactList items={[["Owner", task.owner || 'Unassigned'], ["Ready", task.ready ? 'Yes' : 'No'], ["Created", timestamp(task.created_at)], ["Updated", timestamp(task.updated_at)]]} /><Link className="work-button" to={projectRecordHref('session', task.session_id, selection)}>Open session</Link>{task.parent_id && <Link to={projectRecordHref('task', task.parent_id, selection)}>Parent {task.parent_id}</Link>}<RecordReferences binding={binding} /></aside></div>
 </article>
}
export default function TaskExplorerPage() {
 const catalogueRef = useRef<HTMLDivElement>(null)
 const { taskId } = useParams<{ taskId: string }>()
 const navigate = useNavigate()
 const [query, setQuery] = useState('')
 const [searchMode, setSearchMode] = useState<TaskSearchMode>('fts')
 const [status, setStatus] = useState<TaskStatus | 'all'>('all')
 const [flagged, setFlagged] = useState<boolean | undefined>(undefined)
 const [blocked, setBlocked] = useState<boolean | undefined>(undefined)
 const catalogue = useTaskCatalogue(query, status, flagged, blocked, searchMode)
 const [closedKey, setClosedKey] = useState<string | null>(null)
 const [result, setResult] = useState<{ key: string; task: TaskRecord | null; error: string } | null>(null)
 const [detailRevision, setDetailRevision] = useState(0)
 const [exportingKey, setExportingKey] = useState<string | null>(null)
 const [exportError, setExportError] = useState('')
 const exporter = useRef<AbortController | null>(null)
 const detailReader = useRef<AbortController | null>(null)
 const selected = taskId ?? (closedKey === catalogue.key ? '' : catalogue.tasks[0]?.id ?? '')
 const requestKey = JSON.stringify([catalogue.key, selected, detailRevision])
 const currentResult = catalogue.selection && catalogue.ready && result?.key === requestKey ? result : null
 const detail = currentResult?.task ?? null
 const dossierRef = useDossierFocus(Boolean(taskId && detail))
 const detailError = currentResult?.error ?? ''
 const detailLoading = Boolean(selected && catalogue.selection && !currentResult)
 const exporting = exportingKey === catalogue.targetKey
 const catalogueHref = catalogue.selection ? '/task/explorer?' + new URLSearchParams({ selection: encodeProjectLocator(catalogue.selection) }).toString() : null
 const previousSelection = useRef(catalogue.targetKey)
 useEffect(() => {
  if (catalogueHref && previousSelection.current !== catalogue.targetKey) { const previous = previousSelection.current; previousSelection.current = catalogue.targetKey; if (previous !== 'null') navigate(catalogueHref, { replace: true }) }
 }, [catalogue.targetKey, catalogueHref, navigate])
 useEffect(() => () => exporter.current?.abort(), [catalogue.targetKey])
 const readDetail = useCallback(async () => {
  detailReader.current?.abort()
  const controller = new AbortController(); detailReader.current = controller
  if (!selected || !catalogue.selection) return
  try {
   const task = await taskApi.getTask(catalogue.selection, selected, controller.signal)
   if (!controller.signal.aborted) setResult({ key: requestKey, task, error: '' })
  } catch (cause) {
   if (!controller.signal.aborted) {
    invalidateTaskWorkspace(cause)
    setResult({ key: requestKey, task: null, error: cause instanceof Error ? cause.message : 'Unable to read task' })
    throw cause
   }
  }
 }, [catalogue.selection, requestKey, selected])
 useEffect(() => {
  let active = true
  queueMicrotask(() => { if (active) void readDetail().catch(() => {}) })
  return () => { active = false; detailReader.current?.abort() }
 }, [readDetail])
 const refreshCatalogue = catalogue.refresh
 const refresh = useCallback(() => refreshAll([refreshCatalogue(), readDetail()]), [refreshCatalogue, readDetail])
 usePageRefresh(refresh)
 const exportAll = async () => {
  const selection = catalogue.selection
  if (!selection) return
  exporter.current?.abort(); const controller = new AbortController(); exporter.current = controller; setExportingKey(catalogue.targetKey); setExportError('')
  try {
   const tasks: TaskRecord[] = []
   let cursor: string | undefined
   do {
    const page = await taskApi.find(selection, { kind: 'task', limit: 100, cursor }, controller.signal)
    for (const item of page.items) tasks.push(await taskApi.getTask(selection, item.id, controller.signal))
    cursor = page.cursor
   } while (cursor)
   if (!controller.signal.aborted) downloadNativeJson({ selection: { project_id: selection.project_id, project_version: selection.project_version }, tasks }, 'graphit-tasks.json')
  } catch (error) { if (!controller.signal.aborted) { invalidateTaskWorkspace(error); setExportError(error instanceof Error ? error.message : 'Unable to export tasks') } }
  finally { if (!controller.signal.aborted) setExportingKey(null) }
 }
 return <WorkPage><WorkHeader title="Tasks" description="Inspect the work, its progress and its history." /><TaskModeToggle mode="tasks" />
 {!catalogue.ready ? <TaskWorkspaceNotice /> : <>
 <TaskFilters searchMode={searchMode} onSearchMode={setSearchMode} query={query} onQuery={setQuery} status={status} onStatus={setStatus} flagged={flagged} onFlagged={setFlagged} blocked={blocked} onBlocked={setBlocked} actions={<><button className="work-button" onClick={() => void refresh().catch(() => {})}>Refresh</button><button className="work-button" disabled={exporting || !catalogue.selection} onClick={() => void exportAll()}><Download size={15} />Export all tasks</button></>} />
 {(catalogue.error || exportError) && <WorkNotice tone="error" title="Unable to read tasks">{catalogue.error || exportError}<button className="work-button" onClick={() => void refresh().catch(() => {})}>Retry</button></WorkNotice>}
 {catalogue.paginationError && <WorkNotice tone="error" title="Unable to load more tasks">{catalogue.paginationError}</WorkNotice>}
 {query.trim() && searchMode !== 'fts' && <p className="work-muted">Semantic results become available as background embedding advances. Hybrid also includes text matches.</p>}
 <div className="work-catalogue-summary"><span>{catalogue.tasks.length}{catalogue.cursor ? '+' : ''} tasks in loaded pages</span><span>Select a task to review it</span></div>
 <div ref={catalogueRef} tabIndex={-1} className="work-table-wrap work-catalogue" aria-label="Task catalogue"><table className="work-table"><thead><tr><th>Work item</th><th>Status</th><th>Owner</th><th>Priority</th><th>Readiness</th></tr></thead><tbody>{catalogue.tasks.map(task => <tr key={task.id} className={selected === task.id ? 'selected' : ''}><td><button className="record-title" onClick={() => { if (selected === task.id && !detail) setDetailRevision(value => value + 1); if (catalogue.selection) navigate(projectRecordHref('task', task.id, catalogue.selection), { replace: true }) }}>{task.title}</button><small><code>{task.id}</code> <Link title="Open linked session" to={catalogue.selection ? projectRecordHref('session', task.session_id, catalogue.selection) : '/task/sessions'}>Session</Link>{task.score !== undefined && <span title="Search score"> · {task.score.toFixed(3)}</span>}</small></td><td><WorkStatusBadge status={task.status} /></td><td>{task.owner || 'Unassigned'}</td><td>P{task.priority}</td><td>{task.flagged ? 'Flagged' : task.ready ? 'Ready' : 'Not ready'}</td></tr>)}</tbody></table>{catalogue.loading && <LoadingSpinner label="Loading tasks…" />}{!catalogue.loading && !catalogue.tasks.length && !catalogue.error && <WorkEmpty title="No tasks match this view.">Change a filter or choose a project with recorded work.</WorkEmpty>}{catalogue.cursor && <button className="work-button" disabled={catalogue.loadingMore} onClick={() => void catalogue.loadMore()}>{catalogue.loadingMore ? 'Loading…' : catalogue.paginationError ? 'Retry next page' : 'Load more'}</button>}</div>
 {detailError && <WorkNotice tone="error" title="Unable to read task">{detailError}<button className="work-button" onClick={() => setDetailRevision(value => value + 1)}>Retry task</button></WorkNotice>}
 {detailLoading ? <LoadingSpinner label="Loading task…" /> : detail && catalogue.selection ? <Dossier key={requestKey} dossierRef={dossierRef} task={detail} selection={catalogue.selection} onBack={() => { catalogueRef.current?.focus(); setClosedKey(catalogue.key); if (catalogueHref) navigate(catalogueHref, { replace: true }) }} /> : !detailError && <WorkEmpty title="Select a task">Choose a task to inspect its record.</WorkEmpty>}
 </>}
 </WorkPage>
}
