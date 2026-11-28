import type { HistoryEntry, Progress, TaskComment } from '@/api/task'
import { nativeTimestamp as timestamp } from '@/api/nativeJson'
import { WorkNotice, WorkSection } from '@/components/shared/EngineeringUI'
import { MarkdownContent } from '@/components/wiki/WikiMarkdown'

const rich = (content: string) => <MarkdownContent content={content} />

export function LatestProgress({ progress }: { progress?: Progress }) {
 if (!progress) return null
 return <>
  {progress.next_step && <WorkNotice title="Next step">{rich(progress.next_step)}</WorkNotice>}
  <WorkSection title="Latest progress" description={timestamp(progress.at)}>{rich(progress.summary)}</WorkSection>
 </>
}

export function RecordHistory({ id, history = [] }: { id: string; history?: HistoryEntry[] }) {
 return <WorkSection id={id} title="History" description="The latest 50 changes, oldest first.">
  <div className="work-timeline">{history.map((entry, index) => <article key={index}>
   <time>{timestamp(entry.at)}</time><h3>{entry.kind.replace(/_/g, ' ')}</h3><small>{entry.actor}</small>
   {entry.fields_changed?.length ? <p>Changed: {entry.fields_changed.join(', ')}</p> : null}
  </article>)}</div>
  {!history.length && <p>No history recorded.</p>}
 </WorkSection>
}

export function RecordComments({ id, comments = [] }: { id: string; comments?: TaskComment[] }) {
 return <WorkSection id={id} title="Comments">
  <div className="work-timeline">{comments.map(comment => <article key={comment.id}><small>{comment.kind} · {comment.actor} · {timestamp(comment.at)}</small>{rich(comment.body)}</article>)}</div>
  {!comments.length && <p>No comments recorded.</p>}
 </WorkSection>
}
