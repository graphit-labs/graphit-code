import { useCallback, useEffect, useRef, useState } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { taskApi, type SessionHead, type SessionRecord, type TaskContext, type TaskStatus } from '@/api/task'
import { nativeTimestamp as timestamp } from '@/api/nativeJson'
import { encodeProjectLocator, projectRecordHref } from '@/api/nativeRecordNavigation'
import { WorkPage, WorkHeader, WorkStatusBadge, WorkNotice, WorkEmpty, WorkSearch, SessionTaskProgress } from '@/components/shared/EngineeringUI'
import { StyledSelect } from '@/components/shared/StyledSelect'
import { LoadingSpinner } from '@/components/shared/LoadingSpinner'
import { refreshAll, usePageRefresh } from '@/components/layout/WorkspaceRefresh'
import { useAppStore } from '@/store/appStore'
import { invalidateTaskWorkspace, taskContextKey, useTaskWorkspace } from './taskWorkspaceState'
import { TaskWorkspaceNotice } from './TaskWorkspace'
import { TaskModeToggle } from './TaskModeToggle'
import { TaskCatalogueToolbar } from './TaskCatalogueToolbar'
import { SessionDossier } from './SessionDossier'
import { useDossierFocus } from './useDossierFocus'

export default function SessionExplorerPage() {
 const catalogueRef = useRef<HTMLDivElement>(null)
 const { sessionId } = useParams<{ sessionId: string }>()
 const navigate = useNavigate()
 const { selection, phase } = useTaskWorkspace()
 const browserKey = useAppStore(state => JSON.stringify([state.apiBase, state.webIdentity]))
 const ready = phase === 'ready' && selection !== null
 const scopeKey = taskContextKey(selection)
 const [query, setQuery] = useState('')
 const [status, setStatus] = useState<TaskStatus | 'all'>('all')
 const [activeOnly, setActiveOnly] = useState(false)
 const [refresh, setRefresh] = useState(0)
 const key = JSON.stringify([scopeKey, browserKey, refresh])
 const [closedKey, setClosedKey] = useState<string | null>(null)
 const [catalogue, setCatalogue] = useState<{ key: string; heads: SessionHead[]; error: string } | null>(null)
 const [detail, setDetail] = useState<{ key: string; id: string; session: SessionRecord | null; error: string } | null>(null)
 const headReader = useRef<AbortController | null>(null)
 const reader = useRef<AbortController | null>(null)
 const previousScope = useRef(scopeKey)
 const readHeads = useCallback(async () => {
  headReader.current?.abort()
  const controller = new AbortController(); headReader.current = controller
  if (!ready || !selection) return
  try {
   const page = await taskApi.sessionHeads(selection, controller.signal)
   if (!controller.signal.aborted) setCatalogue({ key, heads: page.items, error: '' })
  } catch (cause) {
   if (!controller.signal.aborted) {
    invalidateTaskWorkspace(cause)
    setCatalogue({ key, heads: [], error: cause instanceof Error ? cause.message : 'Unable to read sessions' })
    throw cause
   }
  }
 }, [ready, key, selection])
 useEffect(() => { let active = true; queueMicrotask(() => { if (active) void readHeads().catch(() => {}) }); return () => { active = false; headReader.current?.abort() } }, [readHeads])
 const current = catalogue?.key === key && ready ? catalogue : null
 const selected = sessionId ?? (closedKey === key ? '' : current?.heads[0]?.id ?? '')
 const error = current?.error ?? ''
 const loading = ready && !current
 const currentResult = current && detail?.key === key && detail.id === selected ? detail : null
 const session = currentResult?.session ?? null
 const detailError = currentResult?.error ?? ''
 const detailLoading = Boolean(current && selected && !currentResult)
 const dossierRef = useDossierFocus(Boolean(sessionId && session))
 const catalogueHref = selection ? '/task/sessions?' + new URLSearchParams({ selection: encodeProjectLocator(selection) }).toString() : null
 useEffect(() => {
  if (catalogueHref && previousScope.current !== scopeKey) { const previous = previousScope.current; previousScope.current = scopeKey; if (previous !== 'null') navigate(catalogueHref, { replace: true }) }
 }, [scopeKey, catalogueHref, navigate])
 const readSession = useCallback(async () => {
  reader.current?.abort()
  const controller = new AbortController(); reader.current = controller
  if (!ready || !selection || !selected) return
  try {
   const value = await taskApi.getSession(selection, selected, controller.signal)
   if (!controller.signal.aborted) setDetail({ key, id: selected, session: value, error: '' })
  } catch (cause) {
   if (!controller.signal.aborted) {
    invalidateTaskWorkspace(cause)
    setDetail({ key, id: selected, session: null, error: cause instanceof Error ? cause.message : 'Unable to read session' })
    throw cause
   }
  }
 }, [ready, selection, selected, key])
 useEffect(() => { let active = true; queueMicrotask(() => { if (active) void readSession().catch(() => {}) }); return () => { active = false; reader.current?.abort() } }, [readSession])
 usePageRefresh(useCallback(() => refreshAll([readHeads(), readSession()]), [readHeads, readSession]))
 const text = query.trim().toLocaleLowerCase()
 const heads = (current?.heads ?? []).filter(head => (!text || (head.title + ' ' + head.id).toLocaleLowerCase().includes(text)) && (status === 'all' || head.status === status) && (!activeOnly || head.status === 'open' || head.status === 'in_progress'))
 const open = (context: TaskContext, id: string) => navigate(projectRecordHref('session', id, context), { replace: true })
 return <WorkPage><WorkHeader title="Sessions" description="Resume the request with its decisions and next action intact." /><TaskModeToggle mode="sessions" />
 {!ready || !selection ? <TaskWorkspaceNotice /> : <>
 <TaskCatalogueToolbar search={<WorkSearch label="Search session titles" value={query} onChange={setQuery} placeholder="Filter loaded titles or IDs" />}><StyledSelect aria-label="Filter session status" menuLabel="Session statuses" value={status} onChange={event => setStatus(event.target.value as TaskStatus | 'all')}><option value="all">All statuses</option><option value="open">Open</option><option value="in_progress">In progress</option><option value="completed">Completed</option><option value="cancelled">Cancelled</option></StyledSelect><button className="work-button" aria-pressed={activeOnly} onClick={() => setActiveOnly(value => !value)}>Active only</button><button className="work-button" onClick={() => setRefresh(value => value + 1)}>Refresh</button></TaskCatalogueToolbar>
 {error && <WorkNotice tone="error" title="Unable to read sessions">{error}<button className="work-button" onClick={() => setRefresh(value => value + 1)}>Retry</button></WorkNotice>}
 <div className="work-catalogue-summary"><span>{heads.length} of {current?.heads.length ?? 0} sessions</span></div>
 <div ref={catalogueRef} tabIndex={-1} className="work-table-wrap work-catalogue" aria-label="Session catalogue"><table className="work-table"><thead><tr><th>Request</th><th>Status</th><th>Tasks</th><th>Owner</th><th>Updated</th></tr></thead><tbody>{heads.map(head => <tr key={head.id} className={selected === head.id ? 'selected' : ''}><td><button className="record-title" onClick={() => open(selection, head.id)}>{head.title}</button><small><code>{head.id}</code></small></td><td><WorkStatusBadge status={head.status} /></td><td><SessionTaskProgress completed={head.completed_tasks} total={head.total_tasks} /></td><td>{head.owner || 'Unassigned'}</td><td>{timestamp(head.updated_at)}</td></tr>)}</tbody></table>{loading && <LoadingSpinner label="Loading sessions…" />}{!loading && !heads.length && !error && <WorkEmpty title="No sessions match this view.">Try another title, status or project.</WorkEmpty>}</div>
 {detailError && <WorkNotice tone="error" title="Unable to read session">{detailError}<button className="work-button" onClick={() => setRefresh(value => value + 1)}>Retry session</button></WorkNotice>}
 {detailLoading ? <LoadingSpinner label="Loading session…" /> : session ? <SessionDossier key={key + session.id} dossierRef={dossierRef} session={session} selection={selection} onBack={() => { catalogueRef.current?.focus(); setClosedKey(key); if (catalogueHref) navigate(catalogueHref, { replace: true }) }} /> : !detailError && <WorkEmpty title="Select a session">Choose a session to inspect its request and linked tasks.</WorkEmpty>}
 </>}
 </WorkPage>
}
