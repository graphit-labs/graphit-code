import { nativeRecordRead } from './nativeRecordRead'
import type { NativeInteger } from './nativeJson'
import type { MemoryClassification, MemoryReadScope } from './nativeMemory'

export interface MemoryDraft { title: string; body: string; classification: MemoryClassification; important: boolean; mandatory: boolean; tags: string[] }
export interface MemoryWritten { id: string; revision: NativeInteger }

/** Last write wins: the server returns the written record's id and revision. */
function write(operation: 'create' | 'update' | 'delete', scope: MemoryReadScope, input: object, signal?: AbortSignal) {
  const path = '/' + (scope.kind === 'project' ? 'memory' : 'user-memory') + '/' + operation
  return nativeRecordRead<MemoryWritten>(path, scope.kind === 'project' ? { selection: scope.selection, input } : { input }, signal)
}

export const nativeMemoryMutationApi = {
  create: (scope: MemoryReadScope, input: MemoryDraft, signal?: AbortSignal) => write('create', scope, input, signal),
  update: (scope: MemoryReadScope, input: Partial<MemoryDraft> & { id: string }, signal?: AbortSignal) => write('update', scope, input, signal),
  remove: (scope: MemoryReadScope, id: string, signal?: AbortSignal) => write('delete', scope, { id }, signal),
}
