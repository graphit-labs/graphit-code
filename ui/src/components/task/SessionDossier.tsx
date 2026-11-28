import type { Ref } from 'react'
import { Link, useLocation } from 'react-router-dom'
import { Download } from 'lucide-react'
import type { SessionRecord, TaskContext } from '@/api/task'
import { downloadNativeJson, nativeTimestamp as timestamp } from '@/api/nativeJson'
import { projectReferenceBinding } from '@/api/nativeRecordReferences'
import { referenceDestinationError } from '@/api/nativeReferenceNavigation'
import { projectRecordHref } from '@/api/nativeRecordNavigation'
import { WorkSection, WorkStatusBadge, WorkNotice, FactList } from '@/components/shared/EngineeringUI'
import { RecordReferences } from '@/components/shared/RecordReferences'
import { MarkdownContent } from '@/components/wiki/WikiMarkdown'
import { LatestProgress, RecordHistory } from './RecordActivity'

const rich = (content: string) => <MarkdownContent content={content} />
export function SessionDossier({ session, selection, onBack, dossierRef }: { session: SessionRecord; selection: TaskContext; onBack: () => void; dossierRef?: Ref<HTMLElement> }) {
 const location = useLocation()
 const binding = projectReferenceBinding(selection, 'session', session.id)
 const destinationError = referenceDestinationError(location.search, binding, true)
 if (destinationError) return <WorkNotice title="Reference destination unavailable" tone="error">{destinationError}</WorkNotice>
 return <article ref={dossierRef} className="work-dossier" aria-label="Session brief">
  <header className="dossier-header"><div><div className="dossier-status"><WorkStatusBadge status={session.status} /><small><code>{session.id}</code> / revision {String(session.revision)}</small></div><h2>{session.title}</h2></div><div className="work-actions"><button className="work-button" onClick={onBack}>Sessions</button><button className="work-button" onClick={() => downloadNativeJson(session, session.id + '.json')}><Download size={15} />Export JSON</button></div></header>
  <nav className="dossier-nav" aria-label="Session record sections"><a href="#session-intent">Request & strategy</a><a href="#session-work">Linked tasks</a><a href="#session-history">History</a></nav>
  <div className="dossier-layout"><div className="dossier-content">
   <LatestProgress progress={session.progress} />
   <WorkSection id="session-intent" title="Request">{rich(session.description ?? '')}</WorkSection><WorkSection title="Strategy">{rich(session.strategy ?? '')}</WorkSection>
   <WorkSection id="session-work" title="Linked tasks">
    {session.tasks.map(task => <p key={task.id}><Link className="record-title" to={projectRecordHref('task', task.id, selection)}>{task.title}</Link> <WorkStatusBadge status={task.status} /></p>)}
    {!session.tasks.length && <p>No tasks are linked to this session yet.</p>}
   </WorkSection>
   <RecordHistory id="session-history" history={session.history} />
  </div><aside className="dossier-context"><h3>Continuity</h3><FactList items={[["Owner", session.owner || 'Unassigned'], ["Created", timestamp(session.created_at)], ["Updated", timestamp(session.updated_at)]]} /><RecordReferences binding={binding} /></aside></div>
 </article>
}
