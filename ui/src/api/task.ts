import { getApiBase } from '@/lib/utils'
import { parseNativeJson, stringifyNativeJson, type NativeInteger } from './nativeJson'

export type TaskStatus = 'open' | 'in_progress' | 'completed' | 'cancelled'
export interface TaskSelection { project_dir?: string; project_id?: string; project_version?: string }
export interface TaskContext { project_dir: string; project_id: string; project_version: string }
/** Display metadata from the authorized inventory; never part of a selection. */
export interface TaskProjectMetadata { project_id: string; name: string }
export interface TaskContexts { contexts: TaskContext[]; current: TaskContext | null; projects?: TaskProjectMetadata[] }
export interface TaskSchedule { start_date?: string; end_date?: string; due_date?: string }
export interface TaskTimelineItem { id: string; title: string; status: TaskStatus; depends_on: readonly string[]; schedule?: TaskSchedule | null }
export interface Progress { summary: string; next_step?: string; at: NativeInteger }
export interface HistoryEntry { at: NativeInteger; actor: string; kind: string; fields_changed?: string[] }
export type CommentKind = 'progress' | 'note' | 'decision' | 'problem' | 'lesson' | 'knowledge'
export interface TaskComment { id: string; kind: CommentKind; body: string; actor: string; at: NativeInteger }
export interface TaskSummary extends TaskTimelineItem {
 kind?: 'task'; session_id: string; task_type: string; priority: number; parent_id?: string; owner?: string
 flagged: boolean; ready: boolean; created_at: NativeInteger; updated_at: NativeInteger; score?: number
}
export interface SessionHead { kind?: 'session'; id: string; title: string; status: TaskStatus; owner?: string; completed_tasks: NativeInteger; total_tasks: NativeInteger; updated_at: NativeInteger }
interface RecordBase { id: string; title: string; description?: string; status: TaskStatus; owner?: string; progress?: Progress; references: unknown[]; revision: NativeInteger; created_at: NativeInteger; updated_at: NativeInteger; history?: HistoryEntry[] }
export interface TaskRecord extends RecordBase {
 kind: 'task'; session_id: string; task_type: string; priority: number; ready: boolean; flagged: boolean; parent_id?: string
 depends_on: string[]; schedule?: TaskSchedule; acceptance: string[]; commit?: string; comments?: TaskComment[]
}
export interface SessionRecord extends RecordBase { kind: 'session'; strategy?: string; tasks: TaskSummary[] }
export type TaskSearchMode = 'fts' | 'semantic' | 'hybrid'
export interface FindInput { kind?: 'task' | 'session'; text?: string; mode?: TaskSearchMode; status?: TaskStatus; session_id?: string; blocked?: boolean; flagged?: boolean; limit?: number; cursor?: string }
export interface Page<T> { items: T[]; cursor?: string }

export class TaskReadError extends Error {
 constructor(public readonly status: number, message?: string) { super(message ?? 'Task request failed (HTTP ' + status + ')') }
}
const modelMessages: Record<string, string> = {
 model_disabled: 'Embedding is disabled for this project. Use Text search or enable embedding.',
 model_unavailable: 'The embedding service is unavailable. Use Text search or check the configured service.',
 embedding_service_unavailable: 'The embedding service is unavailable. Use Text search or check the configured service.',
 embedding_service_failure: 'The embedding service failed to return a valid result. Retry or check the configured service.',
 invalid_embedding_response: 'The embedding service failed to return a valid result. Retry or check the configured service.',
}
async function taskRead<T>(operation: 'contexts' | 'catalogue' | 'get' | 'session-heads', selection: TaskSelection, input: unknown, signal?: AbortSignal): Promise<T> {
 const base = getApiBase().replace(/\/$/, '')
 const response = await fetch(base + (base.endsWith('/api') ? '' : '/api') + '/tasks/' + operation, {
  method: 'POST', credentials: 'same-origin', signal,
  headers: { 'Content-Type': 'application/json', 'X-Graphit-Request': 'ui' },
  body: stringifyNativeJson({ selection, ...(input === undefined ? {} : { input }) }),
 })
 if (!response.ok) {
  let message: string | undefined
  try {
   const { error } = parseNativeJson<{ error?: { code?: string; message?: string } }>(await response.text())
   message = (error?.code && modelMessages[error.code]) || error?.message || undefined
  } catch { /* Keep the HTTP status when the body is not a JSON error. */ }
  throw new TaskReadError(response.status, message)
 }
 return parseNativeJson<T>(await response.text())
}
export const taskApi = {
 contexts: (signal?: AbortSignal) => taskRead<TaskContexts>('contexts', {}, undefined, signal),
 find: <T extends TaskSummary | SessionHead = TaskSummary>(selection: TaskSelection, input: FindInput, signal?: AbortSignal) => taskRead<Page<T>>('catalogue', selection, input, signal),
 getTask: (selection: TaskSelection, id: string, signal?: AbortSignal) => taskRead<TaskRecord>('get', selection, { id, history: true, comments: true }, signal),
 getSession: (selection: TaskSelection, id: string, signal?: AbortSignal) => taskRead<SessionRecord>('get', selection, { id, history: true }, signal),
 sessionHeads: (selection: TaskSelection, signal?: AbortSignal) => taskRead<Page<SessionHead>>('session-heads', selection, undefined, signal),
}
