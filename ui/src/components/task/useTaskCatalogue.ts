import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { taskApi, type FindInput, type TaskContext, type TaskStatus, type TaskSummary, type TaskSearchMode } from '@/api/task'
import { invalidateTaskWorkspace, taskContextKey, useTaskWorkspace } from './taskWorkspaceState'

interface CatalogueState { key: string; selection: TaskContext | null; tasks: TaskSummary[]; cursor: string | null; error: string }
const empty: CatalogueState = { key: '', selection: null, tasks: [], cursor: null, error: '' }
export function useTaskCatalogue(query: string, status: TaskStatus | 'all', flagged?: boolean, blocked?: boolean, searchMode: TaskSearchMode = 'fts') {
 const { selection, phase } = useTaskWorkspace()
 const ready = phase === 'ready' && selection !== null
 const targetKey = taskContextKey(selection)
 const [state, setState] = useState<CatalogueState>(empty)
 const text = query.trim()
 const input = useMemo<FindInput>(() => ({ kind: 'task', ...(text ? { text, mode: searchMode } : {}), ...(status === 'all' ? {} : { status }), ...(flagged === undefined ? {} : { flagged }), ...(blocked === undefined ? {} : { blocked }) }), [text, searchMode, status, flagged, blocked])
 const key = JSON.stringify([targetKey, input])
 const [moreKey, setMoreKey] = useState<string | null>(null)
 const [pageFailure, setPageFailure] = useState<{ key: string; message: string } | null>(null)
 const [busyKey, setBusyKey] = useState<string | null>(null)
 const reader = useRef<AbortController | null>(null)
 const more = useRef<AbortController | null>(null)
 const refresh = useCallback(async () => {
  reader.current?.abort(); more.current?.abort()
  setMoreKey(null); setPageFailure(null)
  if (!ready || !selection) return
  const controller = new AbortController(); reader.current = controller; setBusyKey(key)
  try {
   const page = await taskApi.find(selection, input, controller.signal)
   if (!controller.signal.aborted) setState({ key, selection, tasks: page.items, cursor: page.cursor ?? null, error: '' })
  } catch (cause) {
   if (!controller.signal.aborted) {
    invalidateTaskWorkspace(cause)
    setState({ ...empty, key, error: cause instanceof Error ? cause.message : 'Unable to read tasks' })
    throw cause
   }
  } finally { if (!controller.signal.aborted) setBusyKey(null) }
 }, [ready, selection, key, input, setState])
 useEffect(() => {
  const timer = window.setTimeout(() => void refresh().catch(() => {}), 200)
  return () => { window.clearTimeout(timer); reader.current?.abort(); more.current?.abort() }
 }, [refresh])
 const current = state.key === key && ready ? state : { ...empty, key }
 const loading = ready && (state.key !== key || busyKey === key)
 const loadingMore = moreKey === key
 const loadMore = async () => {
  if (!current.selection || !current.cursor || loadingMore) return
  const controller = new AbortController(); more.current = controller; setMoreKey(key); setPageFailure(null)
  try {
   const page = await taskApi.find(current.selection, { ...input, cursor: current.cursor }, controller.signal)
   if (!controller.signal.aborted) setState(previous => previous.key === key ? { ...previous, tasks: [...new Map([...previous.tasks, ...page.items].map(task => [task.id, task])).values()], cursor: page.cursor ?? null, error: '' } : previous)
  } catch (cause) {
   if (!controller.signal.aborted) {
    invalidateTaskWorkspace(cause)
    setPageFailure({ key, message: cause instanceof Error ? cause.message : 'Unable to load next page' })
   }
  } finally { if (!controller.signal.aborted) setMoreKey(null) }
 }
 return { ...current, targetKey, ready, loading, loadingMore, paginationError: ready && pageFailure?.key === key ? pageFailure.message : '', loadMore, refresh }
}
