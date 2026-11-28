import { z } from 'zod'
import { nativeRecordMultipartResponse, nativeRecordResponse } from './nativeRecordRead'
import { parseNativeJson, stringifyNativeJson, type NativeInteger } from './nativeJson'

export const fileKinds = ['skill', 'command', 'workflow', 'agent', 'rule', 'mcp', 'language', 'power'] as const
export type FileKind = typeof fileKinds[number]
export type ArtifactKind = FileKind | 'ast' | 'knowledge'
export const artifactKinds = [...fileKinds, 'ast', 'knowledge'] as const
export const localInstallKinds = ['agent', 'skill', 'command', 'workflow'] as const
export type LocalInstallKind = typeof localInstallKinds[number]
export const isLocalInstallKind = (kind: ArtifactKind): kind is LocalInstallKind => localInstallKinds.some(value => value === kind)
export interface AuthoredProject { project_id: string; project_version: string }
export interface AuthoredResource { artifact_type: ArtifactKind; id: string; version: string; name: null }
export interface AuthoredSelection extends AuthoredProject { artifact_type: ArtifactKind; id: string; version: string }
export interface AuthoredQuery extends AuthoredProject { artifact_type?: ArtifactKind; id?: string; version?: string; cursor?: string; limit: number }
export interface AuthoredPage extends AuthoredProject { status: 'ok'; entries: AuthoredResource[]; next_cursor: string | null }
export interface AuthoredReview extends AuthoredSelection {
  status: 'ok'; source: 'Resources'; metadata: null
  entries: { path: string; kind: 'File' | 'Directory'; bytes: NativeInteger }[]; next_offset: number | null
}
export interface AuthoredContent extends AuthoredSelection { status: 'ok'; content: { path: string; content: string; bytes: NativeInteger } }
export const nativeBindings = ['antigravity', 'claude', 'codex', 'cursor', 'kiro-v3', 'opencode', 'qwen', 'kimi'] as const
export type NativeBinding = typeof nativeBindings[number]
export type HubScope = { kind: 'global_cache' } | { kind: 'project'; project_id: string; project_version: string }
export type HubOrigin = { transport: 'broker'; provider: string } | { transport: 'standalone'; provider: string; profile?: string | null }
export type HubSource = { transport: 'broker'; provider: string } | { transport: 'standalone'; provider: string; profile?: string }
export interface CatalogArtifact {
  artifact_type: ArtifactKind; id: string; name: string; description: string | null
  tags: string[]; author: string | null; latest: string | null; versions: string[]
}
export interface ProjectPage { status: 'ok'; projects: { id: string; name: string }[]; next_cursor: string | null }
export interface ArtifactPage { status: 'ok'; producer: string; artifacts: CatalogArtifact[]; next_cursor: string | null }
export const sourceOrigins = ['HubCache', 'Resources', 'LocalLink'] as const
export type SourceOrigin = typeof sourceOrigins[number]
export interface InstalledFile {
  artifact_type: FileKind; id: string; version: string; producer: string
  target: { kind: 'global_cache' } | { kind: 'native_binding'; binding: NativeBinding } | { kind: 'shared_adapter'; adapter: string }
  source_origin: SourceOrigin; origin: HubOrigin | null; alias: string | null; entry_name: string | null
  display: { name: string; description: string | null; tags: string[] } | null
}
export interface InstalledFilePage { status: 'ok'; scope: HubScope; entries: InstalledFile[]; next_offset: number | null }
export interface RemoteSelection { transport: 'broker' | 'standalone'; provider: string; profile?: string; producer: string; artifact_type: FileKind; id: string; version: string; exact: boolean }
export type PhysicalMode = 'copy'
export interface InstallSelection { selection: RemoteSelection; scope: HubScope; binding?: NativeBinding; alias?: string; entry_name?: string; mode?: PhysicalMode }
export interface LocalInstallSelection { source: AuthoredSelection & { artifact_type: LocalInstallKind }; scope: Extract<HubScope, { kind: 'project' }>; binding: NativeBinding; alias?: string; entry_name?: string; mode?: PhysicalMode }
export interface LifecycleSelection { scope: HubScope; artifact_type: FileKind; id: string; version?: string; binding?: NativeBinding }
export type FileOperation = 'install' | 'update' | 'remove' | 'forget' | 'install_local'
export type ArtifactEffect = 'NotApplied' | 'MayHaveApplied' | 'Applied'
export interface PublicationState { change?: string; effect?: ArtifactEffect }
export interface FileEffects { cache?: string; publication?: string | PublicationState; payload_preserved?: boolean }
export interface ForgottenArtifact {
  source: string; destination: string
  mode: 'Link' | { Copy: 'RejectEntryLinks' | 'FollowLinks' }; kind: 'File' | 'Directory'
}
export interface FileOutcome extends FileEffects {
  status: 'ok' | 'error'; operation: FileOperation; scope: HubScope
  source?: 'local'; project?: string; project_version?: string
  artifact_type?: FileKind; id?: string; version?: string; producer?: string; binding?: NativeBinding
  forgotten?: ForgottenArtifact | null
}
export type UpdateAllInput = { scope: Extract<HubScope, { kind: 'project' }>; binding: NativeBinding } | { scope: { kind: 'global_cache' }; binding?: never }
export type UpdateAllItemEffects = FileEffects & Partial<Omit<FileOutcome, 'operation' | 'scope' | 'status'>> & { status: 'ok' | 'error' }
export const updateAllItemCodes = ['authentication_or_permission_denied', 'request_cancelled_or_expired', 'installation_or_release_not_found', 'installation_changed', 'update_failed'] as const
export type UpdateAllItem = { artifact_type: FileKind; id: string; producer: string; previous_version: string; target: InstalledFile['target'] } & (
  { status: 'not_attempted'; outcome?: never; code?: never } | { status: 'ok'; outcome: UpdateAllItemEffects; code?: never } | { status: 'error'; outcome: UpdateAllItemEffects; code: typeof updateAllItemCodes[number] })
export interface UpdateAllOutcome { status: 'ok' | 'error'; operation: 'update_all'; scope: HubScope; global: boolean; items: UpdateAllItem[] }
export class HubUpdateAllError extends Error {
  constructor(public readonly status: number, public readonly code: string | null, public readonly outcome: UpdateAllOutcome | null,
    public readonly effects: FileEffects | null, public readonly inspectionRequired: boolean, public readonly request: UpdateAllInput,
    public readonly correlated = true, public readonly notAttempted = false) { super('Collective update failed (HTTP ' + status + ')') }
}
export interface FileContent {
  status: 'ok'; source: 'remote' | 'installed'; producer: string; artifact_type: FileKind
  id: string; version: string; content: { path: string; content: string }; cache: 'ephemeral' | 'Verified'
}
export interface InstalledQuery { scope: HubScope; binding?: NativeBinding; artifact_type?: FileKind; id?: string; version?: string; offset: number; limit: number }
export type MutationSelection = InstallSelection | LifecycleSelection | LocalInstallSelection
export const mutationArtifact = (input: MutationSelection) => 'selection' in input ? input.selection : 'source' in input ? input.source : input
export interface FilePublicationInput {
  project_id: string; project_version: string
  publication: {
    provider: string; artifact_type: FileKind; id: string; version: string; name: string
    description?: string; author?: string; tags?: string[]
    dependencies?: { artifact_type: ArtifactKind; id: string; selector: string }[]
    expected_sha256?: string; set_latest?: boolean
  }
}
export interface FilePublication {
  producer: string; artifact_type: FileKind; id: string; version: string
  archive_sha256: string; payload: string; catalog: string; root_sha256?: never
}
export interface FilePublicationEffects {
  publication?: Partial<FilePublication> | string; project_metadata?: string
  stage?: string; cause?: string; owned_temporary_residue?: string | null; observation_failed?: boolean
}
export interface FilePublicationOutcome extends FilePublicationEffects {
  status: 'published'; publication: FilePublication; project_metadata: string
}
export type PackageUploadMetadata = { project_id: string; project_version: string; publication: (FilePublicationInput['publication'] & { format: 'file' }) | (Omit<FilePublicationInput['publication'], 'artifact_type' | 'expected_sha256' | 'set_latest'> & { format: 'native'; artifact_type: 'ast' | 'knowledge' }) }
export interface NativePublication {
  producer: string; artifact_type: 'ast' | 'knowledge'; id: string; version: string
  root_sha256: string; catalog: string; archive_sha256?: never; payload?: never
}
export type PublicationEffects = Omit<FilePublicationEffects, 'publication'> & { publication?: Partial<FilePublication | NativePublication> | string }
export interface NativePublicationOutcome extends PublicationEffects {
  status: 'published'; publication: NativePublication; project_metadata: string
}
export type PackagePublicationOutcome = FilePublicationOutcome | NativePublicationOutcome
export type PublicationTarget = { project_id: string; project_version: string; publication: { provider: string; artifact_type: ArtifactKind; id: string; version: string } }
export class HubPublicationError extends Error {
  constructor(public readonly status: number, public readonly code: string | null,
    public readonly effects: PublicationEffects | null, public readonly inspectionRequired: boolean,
    public readonly request: FilePublicationInput | PackageUploadMetadata) { super(`Hub publication failed (HTTP ${status})`) }
}
export interface HubUnpublishInput {
  provider: string; producer: string; artifact_type: ArtifactKind; id: string
  target: { kind: 'version'; version: string; expected_sha256?: string } | { kind: 'artifact' }
}
export interface HubRetraction {
  producer: string; artifact_type: ArtifactKind; id: string; targeted_versions: string[]
  desired_latest: string | null; catalog: 'updated' | 'removed'
}
export interface HubUnpublishEffects {
  status?: string; retraction?: Partial<Omit<HubRetraction, 'catalog'>> & { catalog?: string }
  stage?: string; cause?: string; observation_failed?: boolean
}
export interface HubUnpublishOutcome extends HubUnpublishEffects { status: 'unpublished'; retraction: HubRetraction }
export class HubUnpublishError extends Error {
  constructor(public readonly status: number, public readonly code: string | null,
    public readonly effects: HubUnpublishEffects | null, public readonly inspectionRequired: boolean,
    public readonly request: HubUnpublishInput, public readonly correlated = true) { super(`Hub unpublication failed (HTTP ${status})`) }
}
export function unpublishNeedsInspection(effects: HubUnpublishEffects | null): boolean {
  return effects?.observation_failed === true || !effects?.retraction
    || !['not_attempted', 'rejected', 'updated', 'removed'].includes(effects.retraction.catalog ?? '')
}
type JsonObject = Record<string, unknown>
// Response shapes are checked with zod; checks return the original value so u64 bigints stay exact.
const jsonObject = z.record(z.string(), z.unknown())
const object = (value: unknown): value is JsonObject => jsonObject.safeParse(value).success
const is = <T>(schema: z.ZodType<T>, value: unknown): value is T => schema.safeParse(value).success
const text = z.string().min(1)
const nativeCount = z.union([z.number().int().min(0).refine(Number.isSafeInteger), z.bigint().min(0n)])
const relativePath = text.refine(value => !value.startsWith('/') && !value.split('/').includes('..') && !value.includes('\0'))
const nextCursor = z.string().nullable()
const nextOffset = (after: number) => z.number().int().refine(Number.isSafeInteger).refine(value => value > after).nullable()
const versionName = text.refine(value => value.toLowerCase() !== 'latest')
const hubOrigin = z.union([z.object({ transport: z.literal('broker'), provider: z.string() }), z.object({ transport: z.literal('standalone'), provider: z.string(), profile: z.string().nullish() })])
const installedSource = z.union([z.object({ source_origin: z.enum(sourceOrigins), origin: z.null() }), z.object({ source_origin: z.literal('HubCache'), origin: hubOrigin })])
const scope = z.union([z.strictObject({ kind: z.literal('global_cache') }), z.strictObject({ kind: z.literal('project'), project_id: z.string(), project_version: z.string() })])
const authoredEntry = z.object({ artifact_type: z.enum(artifactKinds), id: text, version: text, name: z.null() })
const reviewEntry = z.object({ path: relativePath, kind: z.enum(['File', 'Directory']), bytes: nativeCount })
const retraction = z.object({
  producer: z.string().optional(), artifact_type: z.string().optional(), id: z.string().optional(), catalog: z.string().optional(),
  targeted_versions: z.array(versionName).nonempty().optional(), desired_latest: versionName.nullable().optional(),
})
const unpublishEffects = z.object({
  status: z.string().optional(), stage: z.string().optional(), cause: z.string().optional(), observation_failed: z.boolean().optional(),
  retraction: z.object({
    producer: z.string().optional(), artifact_type: z.string().optional(), id: z.string().optional(), catalog: z.string().optional(),
    targeted_versions: z.array(z.string()).optional(), desired_latest: z.string().nullable().optional(),
  }).optional(),
})
const sha256 = z.string().regex(/^[a-f0-9]{64}$/)
const publicationEffect = z.union([z.string(), z.object({ change: z.string().optional(), effect: z.enum(['NotApplied', 'MayHaveApplied', 'Applied']).optional() })])
const fileEffects = z.object({
  status: z.enum(['ok', 'error']).optional(), cache: z.string().optional(), payload_preserved: z.boolean().optional(), publication: publicationEffect.optional(),
})
const updateItemOutcome = z.object({
  status: z.enum(['ok', 'error']), cache: z.string(), payload_preserved: z.boolean().optional(), publication: publicationEffect,
  id: z.string().optional(), producer: z.string().optional(), artifact_type: z.string().optional(), version: text.optional(),
  project: z.string().optional(), project_version: z.string().optional(), binding: z.string().optional(),
})
const updateTarget = z.union([
  z.strictObject({ kind: z.literal('global_cache') }),
  z.strictObject({ kind: z.literal('native_binding'), binding: z.enum(nativeBindings) }),
  z.strictObject({ kind: z.literal('shared_adapter'), adapter: text }),
])
const updateItem = z.object({ artifact_type: z.enum(fileKinds), id: text, producer: text, previous_version: text, target: updateTarget, status: z.string() })
const updateAll = z.object({ status: z.enum(['ok', 'error']), operation: z.literal('update_all'), scope, global: z.boolean(), items: z.array(z.unknown()) })
const earlyUpdateSummary = z.strictObject({ status: z.literal('error'), operation: z.literal('update'), scope, cache: z.literal('not_attempted'), publication: z.literal('not_attempted') })
const sameScope = (a: HubScope | undefined, b: HubScope) => a?.kind === b.kind && (a.kind === 'global_cache' || (b.kind === 'project' && a.project_id === b.project_id && a.project_version === b.project_version))
const sameAuthoredProject = (a: AuthoredProject, b: AuthoredProject) => a.project_id === b.project_id && a.project_version === b.project_version
const sameAuthoredSelection = (a: AuthoredSelection, b: AuthoredSelection) => sameAuthoredProject(a, b) && a.artifact_type === b.artifact_type && a.id === b.id && a.version === b.version
const errorCode = (envelope: JsonObject | null) => { const parsed = z.object({ error: z.object({ code: z.string() }) }).safeParse(envelope); return parsed.success ? parsed.data.error.code : null }

function retractionMatches(value: unknown, input: HubUnpublishInput, complete: boolean): boolean {
  const parsed = retraction.safeParse(value)
  if (!parsed.success) return false
  const found = parsed.data, versions = found.targeted_versions
  if ((['producer', 'artifact_type', 'id'] as const).some(key => (complete || found[key] !== undefined) && found[key] !== input[key])) return false
  if ((complete || versions !== undefined) && (!versions || new Set(versions).size !== versions.length
    || (input.target.kind === 'version' && (versions.length !== 1 || versions[0] !== input.target.version)))) return false
  if ((complete || found.desired_latest !== undefined) && (found.desired_latest === undefined || (found.desired_latest !== null && versions?.includes(found.desired_latest)))) return false
  if (found.catalog === 'removed' && found.desired_latest !== null) return false
  return !complete || ((found.catalog === 'updated' || found.catalog === 'removed') && (input.target.kind !== 'artifact' || found.catalog === 'removed'))
}

export class HubRequestError extends Error {
  constructor(
    public readonly status: number,
    public readonly code: string | null,
    public readonly outcome: FileOutcome | null,
    public readonly inspectionRequired: boolean,
    public readonly effects: FileEffects | null,
    public readonly request: unknown,
  ) { super(`Hub request failed (HTTP ${status})`) }
}

async function request<T>(path: string, input: unknown, signal?: AbortSignal): Promise<T> {
  // The snapshot names the original selection when a bounded response omits its outcome.
  const captured = structuredClone(input)
  const response = await nativeRecordResponse(path, captured, signal)
  const text = await response.text()
  let body: unknown = null
  try { if (text) body = parseNativeJson<unknown>(text) } catch { /* Keep the actual status and inspection header. */ }
  const envelope = object(body) ? body : null
  const inspection = response.headers.get('X-Graphit-Inspection-Required') === 'request-selection' || envelope?.inspection_required === true
  if (!response.ok || envelope?.status === 'error') {
    throw new HubRequestError(response.status, errorCode(envelope),
      object(envelope?.outcome) ? envelope.outcome as unknown as FileOutcome : null,
      inspection, object(envelope?.effects) ? envelope.effects as FileEffects : null, captured)
  }
  if (!envelope || envelope.status !== 'ok') throw new Error('Invalid Hub response')
  return envelope as T
}

export const hubNative = {
  async authoredList(input: AuthoredQuery, signal?: AbortSignal): Promise<AuthoredPage> {
    const captured = structuredClone(input)
    const result = await request<AuthoredPage>('/hub/authored/list', captured, signal)
    if (!sameAuthoredProject(result, captured) || !is(z.object({ entries: z.array(authoredEntry), next_cursor: nextCursor }), result)
      || (result.next_cursor !== null && result.next_cursor === captured.cursor)
      || !result.entries.every(entry => (!captured.artifact_type || entry.artifact_type === captured.artifact_type)
        && (captured.id === undefined || entry.id === captured.id) && (captured.version === undefined || entry.version === captured.version))) throw new Error('Invalid authored resource page')
    return result
  },
  async authoredReview(input: AuthoredSelection & { offset?: number; limit: number }, signal?: AbortSignal): Promise<AuthoredReview> {
    const captured = structuredClone(input)
    const result = await request<AuthoredReview>('/hub/authored/review', captured, signal)
    if (!sameAuthoredSelection(result, captured) || !is(z.object({ source: z.literal('Resources'), metadata: z.null(), entries: z.array(reviewEntry), next_offset: nextOffset(captured.offset ?? 0) }), result)) throw new Error('Invalid authored resource review')
    return result
  },
  async authoredContent(input: AuthoredSelection & { path: string }, signal?: AbortSignal): Promise<AuthoredContent> {
    if (!is(relativePath, input.path)) throw new Error('Invalid authored resource path')
    const captured = structuredClone(input)
    const result = await request<AuthoredContent>('/hub/authored/content', captured, signal)
    if (!sameAuthoredSelection(result, captured) || !is(z.object({ content: z.object({ path: z.literal(captured.path), content: z.string(), bytes: nativeCount }) }), result)) throw new Error('Invalid authored resource content')
    return result
  },
  async unpublish(input: HubUnpublishInput, signal?: AbortSignal): Promise<HubUnpublishOutcome> {
    const captured = structuredClone(input)
    let response: Response
    try { response = await nativeRecordResponse('/hub/unpublish', captured, signal) }
    catch (cause) {
      if (signal?.aborted) throw cause
      throw new HubUnpublishError(0, null, null, true, captured)
    }
    let body: unknown = null
    try { const text = await response.text(); if (text) body = parseNativeJson<unknown>(text) } catch { /* Preserve actual HTTP status and inspection header. */ }
    const envelope = object(body) ? body : null
    const rawEffects = object(envelope?.outcome) ? envelope.outcome : object(envelope?.effects) ? envelope.effects : null
    const effects = is(unpublishEffects, rawEffects) ? rawEffects as HubUnpublishEffects : null
    const inspection = response.status === 413 || response.headers.get('X-Graphit-Inspection-Required') === 'request-selection'
      || envelope?.inspection_required === true
    const correlated = rawEffects === null || (effects !== null && (effects.retraction === undefined || retractionMatches(effects.retraction, captured, ['updated', 'removed'].includes(effects.retraction.catalog ?? ''))))
    if (!response.ok) throw new HubUnpublishError(response.status, errorCode(envelope),
      effects, inspection || !correlated || unpublishNeedsInspection(effects), captured, correlated)
    if (envelope?.status !== 'unpublished' || !retractionMatches(envelope.retraction, captured, true)) {
      throw new HubUnpublishError(response.status, 'invalid_response', is(unpublishEffects, envelope) ? envelope as HubUnpublishEffects : null, true, captured, false)
    }
    return envelope as unknown as HubUnpublishOutcome
  },
  async publish(input: FilePublicationInput, signal?: AbortSignal): Promise<FilePublicationOutcome> {
    const captured = structuredClone(input)
    const response = await nativeRecordResponse('/hub/files/publish', captured, signal)
    return publicationResponse(response, captured)
  },
  async upload(input: PackageUploadMetadata, file: File, signal?: AbortSignal): Promise<PackagePublicationOutcome> {
    const captured = structuredClone(input), body = new FormData()
    body.append('metadata', stringifyNativeJson(captured))
    body.append('file', file)
    return publicationResponse(await nativeRecordMultipartResponse('/hub/upload', body, signal), captured)
  },
  async projects(input: HubSource & { limit: number; cursor?: string }, signal?: AbortSignal): Promise<ProjectPage> {
    const result = await request<ProjectPage>('/hub/remote/projects', input, signal)
    if (!is(z.object({ projects: z.array(z.unknown()), next_cursor: nextCursor }), result)) throw new Error('Invalid Hub project page')
    return result
  },
  async search(input: HubSource & { producer: string; limit: number; artifact_type?: ArtifactKind; id?: string; version?: string; cursor?: string }, signal?: AbortSignal): Promise<ArtifactPage> {
    const result = await request<ArtifactPage>('/hub/remote/search', input, signal)
    if (!is(z.object({ producer: z.literal(input.producer), artifacts: z.array(z.unknown()), next_cursor: nextCursor }), result)) throw new Error('Invalid Hub artifact page')
    return result
  },
  async installed(input: InstalledQuery, signal?: AbortSignal): Promise<InstalledFilePage> {
    const result = await request<InstalledFilePage>('/hub/installed/files', input, signal)
    if (!sameScope(result.scope, input.scope) || !is(z.object({ entries: z.array(installedSource), next_offset: nextOffset(input.offset) }), result)) throw new Error('Invalid installed FILE page')
    return result
  },
  content(input: { remote: { selection: RemoteSelection; path: string } } | { installed: LifecycleSelection & { version: string; path: string } }, signal?: AbortSignal) {
    return request<FileContent>('/hub/files/content', input, signal)
  },
  async updateAll(input: UpdateAllInput, signal?: AbortSignal): Promise<UpdateAllOutcome> {
    const captured = structuredClone(input), response = await nativeRecordResponse('/hub/files/update', captured, signal)
    let body: unknown = null
    try { const text = await response.text(); if (text) body = parseNativeJson<unknown>(text) } catch { /* Preserve actual HTTP status and inspection header. */ }
    const envelope = object(body) ? body : null
    const inspection = response.status === 413 || response.headers.get('X-Graphit-Inspection-Required') === 'request-selection' || envelope?.inspection_required === true
    if (!response.ok || object(envelope?.error) || envelope?.status === 'error') {
      const hasError = object(envelope?.error), code = errorCode(envelope)
      const observed = hasError ? envelope?.outcome : undefined
      const outcome = validUpdateAllOutcome(observed, captured) ? observed : null
      const earlySummary = is(earlyUpdateSummary, observed) && sameScope(observed.scope, captured.scope) ? observed : null
      const summary = earlySummary ?? (observed === undefined && object(envelope?.effects) ? envelope.effects
        : object(observed) && observed.operation === undefined && observed.scope === undefined && observed.items === undefined ? observed : null)
      const effects = is(fileEffects, summary) ? summary as FileEffects : null
      const correlated = !!code && (observed === undefined || outcome !== null || effects !== null)
      throw new HubUpdateAllError(response.status, code ?? (response.ok ? 'invalid_response' : null), outcome,
        effects, inspection || !correlated, captured, correlated, correlated && earlySummary !== null)
    }
    if (!validUpdateAllOutcome(envelope, captured) || envelope.status !== 'ok') throw new HubUpdateAllError(response.status, 'invalid_response', null, null, true, captured, false)
    return envelope
  },
  async mutate(operation: FileOperation, input: MutationSelection, signal?: AbortSignal) {
    const captured = structuredClone(input)
    const local = 'source' in captured
    if ((operation === 'install_local') !== local) throw new Error('Installation source does not match the operation')
    const result = await request<FileOutcome>(local ? '/hub/authored/install' : '/hub/files/' + operation, captured, signal)
    const artifact = mutationArtifact(captured)
    const versionMatches = 'selection' in captured
      ? is(text, result.version) && (!captured.selection.exact || result.version === artifact.version)
      : artifact.version === undefined || result.version === artifact.version
    if (result.operation !== operation || !sameScope(result.scope, captured.scope)
      || result.id !== artifact.id || result.artifact_type !== artifact.artifact_type
      || result.binding !== captured.binding || !versionMatches
      || ('selection' in captured && result.producer !== captured.selection.producer)
      || (local && (result.source !== 'local' || result.cache !== 'not_attempted' || result.producer !== captured.source.project_id
        || result.project !== captured.scope.project_id || result.project_version !== captured.scope.project_version))) {
      throw new HubRequestError(200, 'invalid_response', result, true, result, captured)
    }
    return result
  },
}

const observedCacheChanges = new Set(['Created', 'Unchanged', 'Removed', 'Updated', 'not_attempted'])

export function effectsNeedInspection(effects: FileEffects): boolean {
  const publication = effects.publication
  return (effects.cache !== undefined && !observedCacheChanges.has(effects.cache))
    || publication === 'Unknown'
    || (typeof publication === 'object' && publication !== null
      && (publication.effect === 'MayHaveApplied' || publication.change === 'Unknown'))
}

const confirmedPublicationChanges = new Set([
  'Physical(Created)', 'Physical(Unchanged)', 'Physical(Removed)', 'Physical(Updated)',
  'MetadataOnly', 'MetadataRemoved', 'VerifiedUnchanged', 'Forgotten',
])

export const mutationCompleted = (outcome: FileOutcome) => {
  const cacheConfirmed = outcome.operation === 'install_local' ? outcome.cache === 'not_attempted' : outcome.operation === 'install' || outcome.operation === 'update'
    ? outcome.cache === 'Created' || outcome.cache === 'Unchanged' || outcome.cache === 'Updated'
    : outcome.cache === undefined || outcome.cache === 'not_attempted'
  return outcome.status === 'ok' && cacheConfirmed && publicationConfirmed(outcome) && !effectsNeedInspection(outcome)
}

export function sourceSelection(origin: HubOrigin): HubSource {
  return origin.transport === 'broker' ? { transport: 'broker', provider: origin.provider }
    : { transport: 'standalone', provider: origin.provider, ...(origin.profile ? { profile: origin.profile } : {}) }
}

export const installedFileKey = (entry: InstalledFile) => JSON.stringify([entry.artifact_type, entry.id, entry.version, entry.producer, entry.target, entry.source_origin, entry.origin, entry.alias, entry.entry_name])

async function publicationResponse(response: Response, captured: FilePublicationInput): Promise<FilePublicationOutcome>
async function publicationResponse(response: Response, captured: PackageUploadMetadata): Promise<PackagePublicationOutcome>
async function publicationResponse(response: Response, captured: FilePublicationInput | PackageUploadMetadata): Promise<PackagePublicationOutcome> {
  const text = await response.text()
  let body: unknown = null
  try { if (text) body = parseNativeJson<unknown>(text) } catch { /* Preserve HTTP status and the inspection header. */ }
  const envelope = object(body) ? body : null
  const inspection = response.headers.get('X-Graphit-Inspection-Required') === 'request-selection' || envelope?.inspection_required === true
  const effects = object(envelope?.outcome) ? envelope.outcome : object(envelope?.effects) ? envelope.effects : null
  if (!response.ok) throw new HubPublicationError(response.status, errorCode(envelope), effects as PublicationEffects | null, inspection, captured)
  const native = 'format' in captured.publication && captured.publication.format === 'native'
  const identity = {
    producer: z.literal(captured.project_id), artifact_type: z.literal(captured.publication.artifact_type),
    id: z.literal(captured.publication.id), version: z.literal(captured.publication.version), catalog: z.literal('published'),
  }
  const publication = native ? z.strictObject({ ...identity, root_sha256: sha256 }) : z.strictObject({ ...identity, archive_sha256: sha256, payload: z.literal('published') })
  if (!is(z.object({ status: z.literal('published'), publication, project_metadata: z.enum(['published', 'unchanged']) }), envelope)) {
    throw new HubPublicationError(response.status, 'invalid_response', envelope as PublicationEffects | null, true, captured)
  }
  return envelope as unknown as PackagePublicationOutcome
}

function validUpdateAllOutcome(value: unknown, input: UpdateAllInput): value is UpdateAllOutcome {
  if (!is(updateAll, value) || !sameScope(value.scope, input.scope) || value.global !== (input.scope.kind === 'global_cache')) return false
  let stopped = false
  for (const raw of value.items) {
    const parsed = updateItem.safeParse(raw)
    if (!parsed.success || !object(raw)) return false
    const item = parsed.data, target = item.target
    if (input.scope.kind === 'global_cache' ? target.kind !== 'global_cache'
      : target.kind === 'global_cache' || (target.kind === 'native_binding' && target.binding !== input.binding)) return false
    if (item.status === 'not_attempted') { if ('outcome' in raw || 'code' in raw) return false; stopped = true; continue }
    const outcome = updateItemOutcome.safeParse(raw.outcome)
    if (stopped || !outcome.success || outcome.data.status !== item.status || !object(raw.outcome) || 'operation' in raw.outcome || 'scope' in raw.outcome) return false
    const effects = outcome.data
    if ((['id', 'producer', 'artifact_type'] as const).some(key => effects[key] !== undefined && effects[key] !== item[key])
      || (effects.project !== undefined && (input.scope.kind !== 'project' || effects.project !== input.scope.project_id))
      || (effects.project_version !== undefined && (input.scope.kind !== 'project' || effects.project_version !== input.scope.project_version))
      || (effects.binding !== undefined && effects.binding !== input.binding)) return false
    if (item.status === 'error') { if (!updateAllItemCodes.some(code => code === raw.code)) return false; stopped = true }
    else if ('code' in raw) return false
  }
  return value.status === 'error' || value.items.every(item => object(item) && item.status === 'ok')
}
export function updateAllNeedsInspection(outcome: UpdateAllOutcome): boolean {
  return outcome.items.some(item => item.outcome !== undefined && effectsNeedInspection(item.outcome))
}
export function updateAllCompleted(outcome: UpdateAllOutcome): boolean {
  return outcome.status === 'ok' && outcome.items.every(item => item.status === 'ok' && item.outcome.status === 'ok'
    && ['Created', 'Unchanged', 'Updated'].includes(item.outcome.cache ?? '') && publicationConfirmed(item.outcome) && !effectsNeedInspection(item.outcome))
}
function publicationConfirmed(effects: FileEffects): boolean {
  const publication = typeof effects.publication === 'string' ? effects.publication : effects.publication?.change
  return publication !== undefined && confirmedPublicationChanges.has(publication)
}
