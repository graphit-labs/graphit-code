import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/client'
import { MESH_FILE, useMeshWrite, type MeshDeleteInput, type MeshKnown, type MeshKind, type MeshNodeType, type MeshSaveInput, type MeshWriteSelection, type MeshWritten } from '@/api/mesh'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'

/** An example identity per kind, shown as the placeholder of the identity field. */
export const IDENTITY_EXAMPLES: Record<MeshKind, string> = {
  http: 'GET /orders/{id}',
  grpc: 'orders.v1.Orders/Get',
  graphql: 'query.order',
  topic: 'kafka:orders',
  package: 'npm:@acme/client',
  database: 'postgres:orders.orders',
  resource: 'postgres://orders-db/orders',
}

/**
 * Errors that name the registered systems the write may mean, in the daemon's words
 * (`Name (id, kind); …`). Those ending in `_conflicts` can be retried with the ids in
 * `confirm_distinct` once a person checked they are different systems.
 */
export const CONFLICT_CODES = ['target_unknown', 'target_ambiguous', 'target_conflicts', 'external_taken', 'external_conflicts', 'resource_conflicts', 'alias_taken', 'alias_conflicts'] as const
export type ConflictCode = (typeof CONFLICT_CODES)[number]

export type Candidate = { id: string; node: MeshNodeType; name?: string }

/** A refused write that names systems to choose from or confirm as different. */
export type Conflict = {
  code: ConflictCode
  /** The daemon's explanation, with the candidates. */
  message: string
  candidates: Candidate[]
  /** Whether "it is a different system" can retry the write. */
  confirmable: boolean
}

/** The systems a conflict message names, in its order: `Name (id, kind)` or `id (kind)`. */
export function parseCandidates(message: string): Candidate[] {
  const found: Candidate[] = []
  for (const match of message.matchAll(/\(([^\s,()]+), (project|resource|external)\)|(?:^|[\s;:])([^\s;()`]+) \((project|resource|external)\)/g)) {
    const id = match[1] ?? match[3]!
    const node = (match[2] ?? match[4]) as MeshNodeType
    // `Name (id, kind)`: the name runs back to the list's separator (`; `, `: ` or `as `).
    const name = match[1] ? message.slice(0, match.index).split(/; |: |\bas /).pop()?.trim() : undefined
    if (!found.some((c) => c.id === id)) found.push({ id, node, ...(name && !name.includes('`') ? { name } : {}) })
  }
  return found
}

export function conflictOf(error: unknown): Conflict | undefined {
  if (!(error instanceof ApiError) || !(CONFLICT_CODES as readonly string[]).includes(error.code)) return undefined
  const code = error.code as ConflictCode
  const message = error.message === error.code.replaceAll('_', ' ') ? '' : error.message
  return { code, message, candidates: parseCandidates(message), confirmable: code.endsWith('_conflicts') }
}

/** The outcome of a write: what the daemon wrote, or why it refused (in words, and as a conflict when it names systems). */
export type Outcome = { ok: true; written: MeshWritten } | { ok: false; error: unknown; message: string; conflict?: Conflict }

/**
 * Saves and deletes entries of a project's `.graphit/mesh.yaml`, with a toast on success. A
 * failure resolves to its message (also toasted unless `quiet`: a form shows it in place) and,
 * when it names systems, the conflict to resolve.
 */
export function useMeshEdit() {
  const { t } = useTranslation()
  const toast = useToast()
  const { save, remove } = useMeshWrite()
  const done =
    (key: 'saved' | 'deleted') =>
    (written: MeshWritten): Outcome => {
      toast({ title: t(`mesh.editor.${key}`, { file: written.file ?? MESH_FILE }) })
      return { ok: true, written }
    }
  const failed =
    (quiet: boolean) =>
    (error: unknown): Outcome => {
      const message = errorMessage(error, t)
      if (!quiet) toast({ tone: 'danger', title: t('mesh.editor.failed'), description: message })
      return { ok: false, error, message, conflict: conflictOf(error) }
    }
  return {
    pending: save.isPending || remove.isPending,
    save: (selection: MeshWriteSelection, input: MeshSaveInput, quiet = false): Promise<Outcome> => save.mutateAsync({ selection, input }).then(done('saved'), failed(quiet)),
    remove: (selection: MeshWriteSelection, input: MeshDeleteInput, quiet = false): Promise<Outcome> => remove.mutateAsync({ selection, input }).then(done('deleted'), failed(quiet)),
  }
}

/** `path` or `path:line` or `path:line-end` as evidence; undefined when blank or malformed. */
export function parseEvidence(text: string): { path: string; line?: number; end_line?: number } | undefined {
  const value = text.trim()
  if (!value) return undefined
  const match = /^(.+?)(?::(\d+)(?:-(\d+))?)?$/.exec(value)
  if (!match) return undefined
  return { path: match[1]!, ...(match[2] ? { line: Number(match[2]) } : {}), ...(match[3] ? { end_line: Number(match[3]) } : {}) }
}

/** A resource identity moved to another server: `postgres://a/orders` on `resource:postgres://b` → `postgres://b/orders`. */
export function onServer(identity: string, candidate: string): string {
  const server = candidate.replace(/^resource:/, '').split('@')[0]!
  const name = /^[^:]+:\/\/[^/]+(\/.*)?$/.exec(identity)?.[1] ?? ''
  return /^[^:]+:\/\/[^/]+$/.test(server) ? `${server}${name}` : server
}

/** The system a dependency points at: a registered one, or a project not installed here (by id and name). */
export type TargetChoice = { id: string; name: string | null; node: MeshNodeType; mapped: boolean; remote?: boolean }

export const choiceOf = (system: MeshKnown): TargetChoice => ({ id: system.id, name: system.name, node: system.node, mapped: system.mapped })

/** What a save sends for a chosen target: its id, and the name of a project not installed here. */
export const targetInput = (choice: TargetChoice) => ({ target: choice.id, ...(choice.remote && choice.name ? { target_name: choice.name } : {}) })
