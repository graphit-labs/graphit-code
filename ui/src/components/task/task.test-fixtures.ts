import type { SessionHead, SessionRecord, TaskContext, TaskRecord, TaskSummary } from '@/api/task'
export const context: TaskContext = { project_dir: '/p', project_id: 'demo', project_version: 'main' }
export const createdAt = Date.parse('2026-10-11T12:34:56.789Z')
export const first: TaskRecord = {
 kind: 'task', id: 'task1', session_id: 'session1', title: 'First task', task_type: 'TASK', priority: 1, status: 'in_progress', ready: true, flagged: false, owner: 'agent-a',
 description: '# Objective\n\nBuild the **first deterministic feature**.\n\nRun `cargo test` and inspect [the contract](https://example.com/contract).',
 depends_on: [], schedule: { start_date: '2024-02-28', end_date: '2024-03-01', due_date: '2024-03-02' }, acceptance: ['The UI shows the **observable outcome**.'],
 progress: { summary: '**Core** landed.', next_step: 'Verify the **Task Explorer** UI.', at: createdAt + 2000 }, references: [], revision: 2, created_at: createdAt, updated_at: createdAt + 2000,
 history: [{ at: createdAt, actor: 'planner', kind: 'created' }, { at: createdAt + 1000, actor: 'agent-a', kind: 'edited', fields_changed: ['description'] }],
 comments: [{ id: 'comment1', kind: 'decision', body: 'Use the **native producer**.', actor: 'agent-a', at: createdAt + 1500 }],
}
export const second: TaskRecord = { ...first, id: 'task2', title: 'Second task', description: 'A follow-up.', status: 'open', ready: false, owner: undefined, depends_on: ['task1'], schedule: undefined, acceptance: [], progress: undefined, revision: 1, history: [], comments: [] }
export function summary({ kind, id, session_id, title, task_type, priority, status, depends_on, schedule, owner, flagged, ready, created_at, updated_at }: TaskRecord): TaskSummary {
 return { kind, id, session_id, title, task_type, priority, status, depends_on, schedule, owner, flagged, ready, created_at, updated_at }
}
export const session: SessionRecord = {
 kind: 'session', id: 'session1', title: 'First session', description: 'Deliver the **native UI**.', strategy: 'Use the **actual producer**.', status: 'in_progress', owner: 'agent-a',
 progress: { summary: '**Checkpoint** saved.', next_step: 'Read **next action**.', at: createdAt + 2000 }, references: [], revision: 4, created_at: createdAt, updated_at: createdAt + 3000,
 tasks: [summary(first), summary(second)], history: [{ at: createdAt, actor: 'planner', kind: 'created' }, { at: createdAt + 3000, actor: 'agent-a', kind: 'edited', fields_changed: ['strategy'] }],
}
export const sessionHead: SessionHead = { kind: 'session', id: 'session1', title: 'First session', status: 'in_progress', owner: 'agent-a', completed_tasks: 0, total_tasks: 2, updated_at: session.updated_at }
