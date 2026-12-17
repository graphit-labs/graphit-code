import { http, HttpResponse } from 'msw'
import { externalSlug, MESH_KINDS, MESH_ROLES, MESH_WRITE_SIDES, type MeshChange, type MeshEntry, type MeshFile, type MeshKind, type MeshNodeType, type MeshRole, type MeshTarget, type MeshWriteSide } from '@/api/mesh'
import { mockMode, mockScenario } from './control'
import {
  impactSource,
  isInterfaceRole,
  MESH_PROJECTS,
  meshFilesSeed,
  meshImpactFixture,
  meshLargeGraphFixture,
  meshLargeImpactSource,
  meshLargeSystemFixture,
  meshOutageFixture,
  normaliseIdentity,
  registeredExternals,
  resolveMeshGraph,
  resolveMeshSystem,
  resourceIdentity,
  resourceNode,
  targetNodeOf,
  type MeshFiles,
} from './fixtures/mesh'
import { fail, latency } from './util'

/*
 * Service mesh (docs/architecture/service_mesh.md, "Endpoints"): the graph, one system's detail,
 * the impact of an interface, the outage of a node and the lookup of registered systems, which the
 * daemon resolves locally or reads from the Broker; and, locally only, a project's
 * `.graphit/mesh.yaml` with strict save and delete (crates/graphit-app/src/mesh_local.rs): a
 * relation points at exactly one registered system, and a system is never registered under a
 * second name without `confirm_distinct`. The files are kept in memory and the graph is resolved
 * from them on every read. Every write adds a revision (crates/graphit-mesh/src/history.rs), so
 * `at`, the history, the comparison and the search answer for the past.
 */

async function guard() {
  await latency()
  if (mockScenario() === 'error') return fail(503, 'mesh_unavailable', 'The daemon could not read the mesh documents.')
  return undefined
}

const isKind = (value: unknown): value is MeshKind => typeof value === 'string' && (MESH_KINDS as readonly string[]).includes(value)
const scope = () => (mockMode() === 'broker' ? 'broker' : 'local')

let files: MeshFiles = meshFilesSeed()

// ── History (crates/graphit-mesh/src/history.rs) ─────────────────────────────

type Revision = { revision: number; recorded_at: string; file: MeshFile }
type History = Record<string, Revision[]>

const daysAgo = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString()

/** Each seeded file is a revision of ten days ago, after an older one that still called a legacy route. */
function historySeed(): History {
  return Object.fromEntries(
    Object.entries(meshFilesSeed()).map(([key, file]) => {
      const older = structuredClone(file)
      const provided = older.provides.shift()
      if (provided) older.provides.push({ ...provided, kind: 'http', identity: 'GET /legacy/{}', role: 'serves', note: 'before the rewrite' })
      return [
        key,
        [
          { revision: 1, recorded_at: daysAgo(40), file: older },
          { revision: 2, recorded_at: daysAgo(10), file: structuredClone(file) },
        ],
      ]
    }),
  )
}
let history: History = historySeed()

export function resetMesh() {
  files = meshFilesSeed()
  history = historySeed()
}

function record(key: string): number {
  const revisions = (history[key] ??= [])
  const revision = (revisions.at(-1)?.revision ?? 0) + 1
  revisions.push({ revision, recorded_at: new Date().toISOString(), file: structuredClone(files[key]!) })
  return revision
}

/** The files as of a moment, or now. */
function filesAt(at: string | null): MeshFiles {
  if (!at) return files
  return Object.fromEntries(
    Object.entries(history).flatMap(([key, revisions]) => {
      const last = revisions.filter((r) => Date.parse(r.recorded_at) <= Date.parse(at)).at(-1)
      return last ? [[key, last.file]] : []
    }),
  )
}
const asOf = (at: string | null) => (at ? { as_of: at } : {})

function facts(file: MeshFile | undefined): Map<string, MeshChange> {
  const found = new Map<string, MeshChange>()
  const add = (change: Omit<MeshChange, 'change' | 'fields'>) => found.set([change.part, change.kind, change.identity, change.target].join('|'), { ...change, change: 'added', fields: [] })
  if (!file) return found
  if (file.description) add({ part: 'description', identity: '', text: file.description })
  for (const alias of file.aliases) add({ part: 'alias', identity: alias })
  for (const external of file.externals) add({ part: 'external', identity: `external:${external.id}`, name: external.name, text: external.note })
  for (const side of ['provides', 'consumes'] as const)
    for (const entry of file[side])
      add({ part: side === 'provides' ? 'interface' : 'dependency', kind: entry.kind, identity: normaliseIdentity(entry.kind, entry.identity), target: targetNodeOf(entry.target), name: entry.target?.name, text: entry.note })
  return found
}

function compare(old: MeshFile | undefined, now: MeshFile | undefined): MeshChange[] {
  const [before, after] = [facts(old), facts(now)]
  const changes: MeshChange[] = []
  for (const [key, change] of after) {
    const previous = before.get(key)
    if (!previous) changes.push(change)
    else if (previous.text !== change.text || previous.name !== change.name) changes.push({ ...change, change: 'changed', fields: [previous.text !== change.text ? 'note' : 'name'] })
  }
  for (const [key, change] of before) if (!after.has(key)) changes.push({ ...change, change: 'removed' })
  return changes
}

const refOf = ({ revision, recorded_at }: Revision) => ({ revision, recorded_at })
const at0 = (params: URLSearchParams) => params.get('at')

/** The history a request names: a project (id or name) at a version, its first by default. */
function historyOf(params: URLSearchParams) {
  const project = MESH_PROJECTS.find((p) => p.id === params.get('project') || p.name === params.get('project'))
  const version = params.get('version') || project?.versions[0]
  const revisions = project && history[`${project.id}@${version}`]
  if (!project || !version || !revisions) return undefined
  const versions = project.versions.filter((v) => history[`${project.id}@${v}`])
  return { project: { id: project.id, name: project.name }, version, versions, revisions }
}

function searchHistory(query: string) {
  const words = query.toLowerCase().split(/\s+/)
  return Object.entries(history).flatMap(([key, revisions]) => {
    const [id, version] = key.split('@') as [string, string]
    const name = MESH_PROJECTS.find((p) => p.id === id)?.name ?? id
    const seen = new Map<string, { change: MeshChange; first: Revision; last: Revision; removed?: Revision }>()
    for (const [index, revision] of revisions.entries()) {
      const now = facts(revision.file)
      for (const [fact, change] of now) seen.set(fact, { change, first: seen.get(fact)?.first ?? revision, last: revision })
      for (const [fact, hit] of seen) if (!now.has(fact) && !hit.removed && index > 0) hit.removed = revision
    }
    return [...seen.values()]
      .filter(({ change }) => words.every((word) => [change.kind, change.identity, change.target, change.name, change.text].join(' ').toLowerCase().includes(word)))
      .map(({ change: { part, kind, identity, target, name: label, text }, first, last, removed }) => ({
        system: { id, name }, version, part, kind, identity, target, name: label, text, current: !removed, first: refOf(first), last: refOf(last), ...(removed ? { removed: refOf(removed) } : {}),
      }))
  })
}

// ── Registry (crates/graphit-mesh/src/registry.rs) ──────────────────────────

type Known = { id: string; node: MeshNodeType; name: string | null; aliases: string[]; mapped: boolean }

const NOISE = new Set(['www', 'api', 'apis', 'com', 'net', 'org', 'io', 'co', 'br', 'dev', 'app', 'svc', 'service', 'internal', 'local', 'cluster', 'default', 'prod', 'production', 'http', 'https'])
const NODE_ORDER: Record<MeshNodeType, number> = { project: 0, resource: 1, external: 2 }

const compact = (text: string) => text.toLowerCase().replace(/[^a-z0-9]/g, '')

function words(text: string): string[] {
  const lower = text.trim().toLowerCase()
  const found = lower.split(/[^a-z0-9]+/).filter((w) => w.length >= 3 && !NOISE.has(w))
  const whole = compact(lower)
  if (whole && !found.includes(whole)) found.push(whole)
  return found
}

/** One edit apart: a stand-in for the daemon's Jaro-Winkler test on longer words. */
function nearly(a: string, b: string): boolean {
  if (Math.min(a.length, b.length) < 5 || Math.abs(a.length - b.length) > 1) return false
  let i = 0
  while (i < a.length && a[i] === b[i]) i++
  return a.slice(i + 1) === b.slice(i + 1) || a.slice(i) === b.slice(i + 1) || a.slice(i + 1) === b.slice(i)
}

function similar(a: string, b: string): boolean {
  const [ca, cb] = [compact(a), compact(b)]
  if (!ca || !cb) return false
  if (ca === cb) return true
  return words(a).some((x) => words(b).some((y) => x === y || (Math.min(x.length, y.length) >= 5 && (x.includes(y) || y.includes(x))) || nearly(x, y)))
}

const namesOf = (known: Known) => [known.id.replace(/^(external|resource):/, ''), ...(known.name ? [known.name] : []), ...known.aliases]

function isExactly(known: Known, query: string): boolean {
  const q = query.trim()
  return known.id === q || namesOf(known).some((name) => name.toLowerCase() === q.toLowerCase() || compact(name) === compact(q))
}

function resembles(known: Known, query: string): boolean {
  if (known.node === 'resource') {
    const mine = /^([^:]+):\/\/([^/@]+)/.exec(known.id.replace(/^resource:/, ''))
    const theirs = /^([^:]+):\/\/([^/@]+)/.exec(resourceIdentity(query.replace(/^resource:/, '')) ?? '')
    return !!mine && !!theirs && mine[1] === theirs[1] && mine[2] !== 'local' && similar(mine[2]!, theirs[2]!)
  }
  return !query.includes('://') && namesOf(known).some((name) => similar(name, query))
}

/** Every system the mesh knows: installed projects, projects entries point at, outside systems and resources. */
function registry(): Known[] {
  const systems = new Map<string, Known>()
  for (const project of MESH_PROJECTS) systems.set(project.id, { id: project.id, node: 'project', name: project.name, aliases: [], mapped: false })
  const defaults = MESH_PROJECTS.flatMap((project) => {
    const version = project.versions.find((v) => v === 'main') ?? project.versions.find((v) => files[`${project.id}@${v}`])
    const file = version ? files[`${project.id}@${version}`] : undefined
    return file ? [{ id: project.id, file }] : []
  })
  for (const { id, file } of defaults) {
    const known = systems.get(id)!
    known.mapped = true
    known.aliases = file.aliases.map((a) => a.toLowerCase())
  }
  for (const { id, file } of defaults) {
    for (const entry of [...file.consumes, ...file.provides]) {
      if (entry.kind === 'resource') {
        const node = resourceNode(id, normaliseIdentity('resource', entry.identity))
        if (node && !systems.has(node)) systems.set(node, { id: node, node: 'resource', name: node.replace(/^resource:/, '').split('@')[0]!, aliases: [], mapped: true })
        continue
      }
      const project = entry.target?.project
      if (project && !systems.has(project)) systems.set(project, { id: project, node: 'project', name: entry.target?.name ?? null, aliases: [], mapped: false })
    }
  }
  for (const [id, external] of registeredExternals(files)) systems.set(`external:${id}`, { id: `external:${id}`, node: 'external', name: external.name, aliases: external.aliases, mapped: true })
  return [...systems.values()]
}

const exact = (systems: Known[], query: string) => systems.filter((s) => isExactly(s, query))
const alike = (systems: Known[], query: string) => systems.filter((s) => !isExactly(s, query) && resembles(s, query))

function lookup(query: string, node: MeshNodeType | undefined) {
  const systems = registry()
  const wanted = (s: Known) => !node || s.node === node
  const found = query.trim()
    ? [...exact(systems, query).filter(wanted).map((s) => ({ ...s, match: 'exact' as const })), ...alike(systems, query).filter(wanted).map((s) => ({ ...s, match: 'similar' as const }))]
    : systems.filter(wanted).map((s) => ({ ...s, match: 'exact' as const }))
  found.sort((a, b) => (a.match === b.match ? 0 : a.match === 'exact' ? -1 : 1) || NODE_ORDER[a.node] - NODE_ORDER[b.node] || (a.name ?? '').localeCompare(b.name ?? '') || a.id.localeCompare(b.id))
  return { format: 'graphit.mesh.lookup/v1', query: query.trim(), systems: found.map(({ aliases, ...s }) => ({ ...s, ...(aliases.length ? { aliases } : {}) })) }
}

/** One line per system, as the daemon writes them into an error message: `payments (01J…, project)`. */
const describe = (systems: Known[]) => systems.map((s) => (s.name ? `${s.name} (${s.id}, ${s.node})` : `${s.id} (${s.node})`)).join('; ')
const dedup = (systems: Known[]) => [...new Map(systems.map((s) => [s.id, s])).values()].sort((a, b) => a.id.localeCompare(b.id))
const CONFIRM = 'If you checked and it is a different system, repeat the call with its id in `confirm_distinct`.'
const confirmLower = CONFIRM.charAt(0).toLowerCase() + CONFIRM.slice(1)

class MeshFailure extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    readonly detail?: string,
  ) {
    super(code)
  }
}
const refuse = (status: number, code: string, detail?: string): never => {
  throw new MeshFailure(status, code, detail)
}

// ── Writes (crates/graphit-app/src/mesh_local.rs) ───────────────────────────

type SaveInput = {
  side?: string
  kind?: unknown
  identity?: string
  role?: string
  version?: string
  target?: string
  target_name?: string
  target_version?: string
  name?: string
  aliases?: string[]
  evidence?: Array<{ path: string; line?: number; end_line?: number }>
  note?: string
  confirm_distinct?: string[]
}

const unconfirmed = (systems: Known[], confirmed: string[] = []) => systems.filter((s) => !confirmed.includes(s.id))
const looksLikeProjectId = (text: string) => /^[0-9A-Z]{26}$/.test(text)

/** The system a dependency points at, strictly: exactly one registered system, never a guess. */
function resolveTarget(input: SaveInput, systems: Known[], own: string): { target: MeshTarget; register?: Known } {
  const reference = input.target?.trim()
  if (!reference)
    return refuse(400, 'target_required', 'A dependency names the system it uses: pass `target` (a project id, name or alias, or `external:<id>`). Find it with the lookup operation; register a system outside Graphit with side `external` first.')
  const version = input.target_version?.trim() || undefined
  let chosen = systems.find((s) => s.id === reference)
  if (!chosen && looksLikeProjectId(reference)) {
    const name = input.target_name?.trim()
    if (!name) return refuse(400, 'target_name_required', `Project ${reference} is not installed here: pass its name in \`target_name\` as the Hub or the Broker shows it.`)
    const clashes = unconfirmed(
      [...exact(systems, name), ...alike(systems, name)].filter((s) => s.id !== reference && s.node !== 'resource'),
      input.confirm_distinct,
    )
    if (clashes.length) return refuse(409, 'target_conflicts', `\`${name}\` may already be registered as ${describe(clashes)}. Point at that system instead, or ${confirmLower}`)
    return { target: { project: reference, name, ...(version ? { version } : {}) } }
  }
  if (!chosen) {
    const found = exact(systems, reference).filter((s) => s.node !== 'resource')
    if (found.length === 0) {
      const near = alike(systems, reference).filter((s) => s.node !== 'resource')
      const hint = near.length ? ` Similar: ${describe(near)}.` : ''
      return refuse(
        404,
        'target_unknown',
        `No registered system is named \`${reference}\`.${hint} Use one of their ids; for a Graphit project not installed here pass its project id (from Hub search) with \`target_name\`; register a system outside Graphit with side \`external\` first.`,
      )
    }
    if (found.length > 1) return refuse(409, 'target_ambiguous', `\`${reference}\` names ${found.length} systems: ${describe(found)}. Pass the id of the one meant.`)
    chosen = found[0]!
  }
  if (chosen.id === own) return refuse(400, 'target_is_self')
  if (chosen.node === 'resource') return refuse(400, 'target_is_resource', 'A resource is its own dependency: save it with kind `resource` and its identity, without a target.')
  if (chosen.node === 'external') return { target: { external: chosen.id.replace(/^external:/, '') }, register: chosen }
  return { target: { project: chosen.id, ...(chosen.name ? { name: chosen.name } : {}), ...(version ? { version } : {}) } }
}

function checkResource(input: SaveInput, systems: Known[], own: string): string {
  const identity = resourceIdentity(input.identity ?? '')
  if (!identity) return refuse(400, 'invalid_resource_identity', 'A resource is `engine://host[/name]` (postgres://orders-db/orders) or a connection URL.')
  const node = resourceNode(own, identity)
  const clashes = unconfirmed(
    dedup([...exact(systems, identity), ...alike(systems, identity)]).filter((s) => s.node === 'resource' && s.id !== node),
    input.confirm_distinct,
  )
  if (clashes.length) return refuse(409, 'resource_conflicts', `\`${identity}\` may be a server already registered as ${describe(clashes)}. Use its identity, or ${confirmLower}`)
  return identity
}

const sameEntry = (entry: MeshEntry, kind: MeshKind, identity: string) => entry.kind === kind && normaliseIdentity(entry.kind, entry.identity) === normaliseIdentity(kind, identity)

function save(file: MeshFile, own: string, input: SaveInput): Record<string, unknown> {
  const identity = (input.identity ?? '').trim()
  const side = input.side as MeshWriteSide
  if (identity.length > 512 || (!identity && side !== 'description')) refuse(400, 'invalid_identity')
  const systems = registry()
  const result: Record<string, unknown> = { saved: true }
  if (side === 'description') {
    if (identity) file.description = identity
    else delete file.description
  } else if (side === 'alias') {
    const alias = identity.toLowerCase()
    const taken = exact(systems, alias).filter((s) => s.id !== own)
    if (taken.length) refuse(409, 'alias_taken', `\`${alias}\` already names ${describe(taken)}.`)
    const clashes = unconfirmed(
      alike(systems, alias).filter((s) => s.id !== own && s.node !== 'resource'),
      input.confirm_distinct,
    )
    if (clashes.length) refuse(409, 'alias_conflicts', `\`${alias}\` looks like ${describe(clashes)}. ${CONFIRM}`)
    if (!file.aliases.includes(alias)) file.aliases = [...file.aliases, alias].sort()
  } else if (side === 'external') {
    const id = externalSlug(identity)
    if (!id) refuse(400, 'invalid_identity')
    const node = `external:${id}`
    const known = systems.find((s) => s.id === node)
    const name = input.name?.trim() || known?.name || refuse(400, 'name_required', 'A new outside system needs a `name`.')
    const aliases = (input.aliases ?? []).map((a) => a.trim().toLowerCase()).filter(Boolean)
    const names = [id, name, ...aliases]
    const others = (s: Known) => s.id !== node && s.node !== 'resource'
    const taken = dedup(names.flatMap((n) => exact(systems, n)).filter(others))
    if (taken.length) refuse(409, 'external_taken', `\`${name}\` is already registered as ${describe(taken)}: point at that system instead of registering it again.`)
    const clashes = unconfirmed(dedup(names.flatMap((n) => alike(systems, n)).filter(others)), input.confirm_distinct)
    if (clashes.length) refuse(409, 'external_conflicts', `\`${name}\` may already be registered as ${describe(clashes)}. Point at that system instead, or ${confirmLower}`)
    const note = input.note?.trim()
    const existing = file.externals.find((e) => e.id === id)
    if (existing) {
      existing.name = name
      existing.aliases = [...new Set([...existing.aliases, ...aliases])].sort()
      if (note) existing.note = note
    } else file.externals = [...file.externals, { id, name, aliases, ...(note ? { note } : {}) }].sort((a, b) => a.id.localeCompare(b.id))
    result.external = node
  } else {
    if (!isKind(input.kind)) refuse(400, 'kind_required')
    const kind = input.kind as MeshKind
    if (input.role && (!(MESH_ROLES as readonly string[]).includes(input.role) || isInterfaceRole(input.role as MeshRole) !== (side === 'provides'))) refuse(400, 'role_does_not_fit_side')
    let stored: string
    let target: MeshTarget | undefined
    if (kind === 'resource') {
      if (input.target) refuse(400, 'target_not_allowed', 'A resource is its own node: save it without a target.')
      stored = checkResource(input, systems, own)
    } else if (side === 'provides') {
      if (input.target) refuse(400, 'target_not_allowed')
      stored = normaliseIdentity(kind, identity)
    } else {
      const resolved = resolveTarget(input, systems, own)
      target = resolved.target
      const register = resolved.register
      if (register && !file.externals.some((e) => `external:${e.id}` === register.id)) {
        file.externals = [...file.externals, { id: register.id.replace(/^external:/, ''), name: register.name ?? '', aliases: register.aliases }].sort((a, b) => a.id.localeCompare(b.id))
      }
      stored = normaliseIdentity(kind, identity)
    }
    if (target) result.target = target
    result.identity = stored
    const entry: MeshEntry = {
      kind,
      identity: stored,
      ...(input.role ? { role: input.role as MeshRole } : {}),
      ...(input.version?.trim() ? { version: input.version.trim() } : {}),
      ...(target ? { target } : {}),
      origin: 'person',
      evidence: (input.evidence ?? []).slice(0, 8),
      ...(input.note?.trim() ? { note: input.note.trim() } : {}),
    }
    const list = file[side as 'provides' | 'consumes']
    const at = list.findIndex((existing) => sameEntry(existing, kind, stored) && targetNodeOf(existing.target) === targetNodeOf(target))
    if (at >= 0) list[at] = entry
    else list.push(entry)
  }
  return result
}

function remove(file: MeshFile, input: SaveInput): void {
  const identity = (input.identity ?? '').trim()
  const side = input.side as MeshWriteSide
  let removed: boolean
  if (side === 'description') {
    removed = file.description !== undefined
    delete file.description
  } else if (side === 'alias') {
    const before = file.aliases.length
    file.aliases = file.aliases.filter((a) => a !== identity.toLowerCase())
    removed = file.aliases.length < before
  } else if (side === 'external') {
    const id = externalSlug(identity)
    if (file.consumes.some((e) => e.target?.external === id)) refuse(409, 'external_in_use', `Dependencies still point at external:${id}: delete or retarget them first.`)
    const before = file.externals.length
    file.externals = file.externals.filter((e) => e.id !== id)
    removed = file.externals.length < before
  } else {
    if (!isKind(input.kind)) refuse(400, 'kind_required')
    const kind = input.kind as MeshKind
    const reference = input.target?.trim()
    let target = reference
    if (reference && !reference.startsWith('external:') && !reference.startsWith('resource:')) {
      const found = exact(registry(), reference)
      if (found.length === 1) target = found[0]!.id
    }
    const list = file[side as 'provides' | 'consumes']
    const kept = list.filter((entry) => !(sameEntry(entry, kind, identity) && (!target || targetNodeOf(entry.target) === target)))
    removed = kept.length < list.length
    file[side as 'provides' | 'consumes'] = kept
  }
  if (!removed) refuse(404, 'mesh_entry_not_found')
}

// ── Handlers ─────────────────────────────────────────────────────────────────

type Body = { selection?: { project_id?: string; project_version?: string }; input?: SaveInput }

/** The checkout a selection names: its version, else the project's first. */
function checkout(project: string | null | undefined, version: string | null | undefined) {
  const installed = MESH_PROJECTS.find((p) => p.id === project)
  if (!installed) return undefined
  const v = version || installed.versions[0]!
  return installed.versions.includes(v) ? { project: installed, version: v, key: `${installed.id}@${v}` } : undefined
}

const fileOf = (key: string): MeshFile => (files[key] ??= { aliases: [], provides: [], consumes: [], externals: [] })

function digest(key: string): string {
  const text = JSON.stringify(files[key] ?? {})
  let hash = 0
  for (let i = 0; i < text.length; i++) hash = (Math.imul(hash, 31) + text.charCodeAt(i)) >>> 0
  return hash.toString(16).padStart(64, '0')
}

async function write(request: Request, operation: (file: MeshFile, own: string, input: SaveInput) => Record<string, unknown> | void) {
  await latency()
  if (request.headers.get('x-graphit-request') !== 'ui') return fail(403, 'local_origin_required')
  if (scope() === 'broker') return fail(404, 'mesh_file_local_only')
  const body = (await request.json().catch(() => ({}))) as Body
  const input = body.input ?? {}
  if (!body.input || 'origin' in input) return fail(400, 'invalid_arguments')
  const selected = checkout(body.selection?.project_id, body.selection?.project_version)
  if (!selected) return fail(400, 'invalid_selection')
  if (!(MESH_WRITE_SIDES as readonly string[]).includes(input.side ?? '')) return fail(400, 'invalid_arguments', 'side must be provides, consumes, alias, external or description')
  // Work on a copy: a refused write leaves the file as it was.
  const file = structuredClone(fileOf(selected.key))
  try {
    const result = operation(file, selected.project.id, input) ?? { deleted: true }
    files[selected.key] = file
    const revision = record(selected.key)
    return HttpResponse.json({ ...result, revision, file: '.graphit/mesh.yaml', system: { id: selected.project.id, name: selected.project.name }, version: selected.version, digest: digest(selected.key) })
  } catch (error) {
    if (error instanceof MeshFailure) return fail(error.status, error.code, error.detail)
    throw error
  }
}

export const meshHandlers = [
  http.get('/api/mesh', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const version = params.get('version') ?? 'default'
    if (version !== 'default' && version !== 'all') return fail(400, 'invalid_arguments', 'version must be default or all')
    const kind = params.get('kind')
    if (kind && !isKind(kind)) return fail(400, 'invalid_arguments', 'unknown kind')
    if (mockScenario() === 'empty' || Object.keys(filesAt(at0(params))).length === 0) return HttpResponse.json({ format: 'graphit.mesh.graph/v2', scope: scope(), systems: [], edges: [] })
    const graph = mockScenario() === 'large' ? meshLargeGraphFixture() : resolveMeshGraph(filesAt(at0(params)), version, scope())
    return HttpResponse.json(kind ? { ...graph, edges: graph.edges.filter((e) => e.kind === kind) } : { ...graph, ...asOf(at0(params)) })
  }),

  http.get('/api/mesh/system', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    if (!project) return fail(400, 'invalid_arguments', 'project is required')
    const detail = mockScenario() === 'large' ? meshLargeSystemFixture(project) : resolveMeshSystem(filesAt(at0(params)), project, params.get('version'), scope())
    const revisions = history[`${project}@${detail?.document.version}`] ?? []
    const last = revisions.filter((r) => !at0(params) || Date.parse(r.recorded_at) <= Date.parse(at0(params)!)).at(-1)
    return detail ? HttpResponse.json({ ...detail, ...asOf(at0(params)), ...(last ? { revision: refOf(last) } : {}) }) : fail(404, 'mesh_system_not_found')
  }),

  http.get('/api/mesh/impact', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    const kind = params.get('kind')
    // No identity: every interface of the kind.
    const identity = params.get('identity') ?? ''
    if (!project || !isKind(kind)) return fail(400, 'invalid_arguments', 'project and kind are required')
    const depth = Math.min(Math.max(Number(params.get('depth') ?? 3) || 3, 1), 8)
    const mesh = mockScenario() === 'large' ? meshLargeImpactSource() : impactSource(filesAt(at0(params)))
    const version = params.get('version') || (resolveMeshSystem(files, project)?.document.version ?? 'main')
    return HttpResponse.json({ ...meshImpactFixture(project, version, kind, identity, depth, mesh), scope: scope() })
  }),

  http.get('/api/mesh/outage', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const project = params.get('project')
    if (!project) return fail(400, 'invalid_arguments', 'project is required')
    const depth = Number(params.get('depth') ?? 6)
    if (!Number.isInteger(depth) || depth < 1 || depth > 12) return fail(400, 'invalid_arguments', 'depth must be 1 to 12')
    const outage = meshOutageFixture(project, depth, mockScenario() === 'large' ? meshLargeImpactSource() : impactSource(filesAt(at0(params))))
    return outage ? HttpResponse.json({ ...outage, scope: scope() }) : fail(404, 'mesh_system_not_found')
  }),

  http.get('/api/mesh/history', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const found = historyOf(params)
    if (!found) return fail(404, 'mesh_system_not_found')
    const before = Number(params.get('before') ?? Infinity)
    const limit = Number(params.get('limit') ?? 20)
    const older = found.revisions.filter((r) => r.revision < before).reverse()
    const page = older.slice(0, limit)
    return HttpResponse.json({
      format: 'graphit.mesh.history/v1',
      scope: scope(),
      system: found.project,
      version: found.version,
      versions: found.versions,
      revisions: page.map((r) => {
        const changes = compare(found.revisions.find((p) => p.revision === r.revision - 1)?.file, r.file)
        const count = (change: MeshChange['change']) => changes.filter((c) => c.change === change).length
        return { ...refOf(r), latest: r === found.revisions.at(-1), added: count('added'), changed: count('changed'), removed: count('removed'), changes: changes.slice(0, 50) }
      }),
      next: older.length > page.length ? page.at(-1)!.revision : null,
    })
  }),

  http.get('/api/mesh/compare', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const found = historyOf(params)
    if (!found) return fail(404, 'mesh_system_not_found')
    const pick = (name: string) => found.revisions.find((r) => r.revision === Number(params.get(name)))
    const to = params.get('to_revision') ? pick('to_revision') : found.revisions.at(-1)
    const from = params.get('revision') ? pick('revision') : found.revisions.at(-2)
    if (!from || !to) return fail(404, 'mesh_revision_not_found')
    return HttpResponse.json({ format: 'graphit.mesh.compare/v1', scope: scope(), system: found.project, version: found.version, from: refOf(from), to: refOf(to), changes: compare(from.file, to.file) })
  }),

  http.get('/api/mesh/search', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const query = new URL(request.url).searchParams.get('query') ?? ''
    const hits = searchHistory(query)
    return HttpResponse.json({ format: 'graphit.mesh.search/v1', scope: scope(), query, total: hits.length, hits: hits.slice(0, 50) })
  }),

  http.get('/api/mesh/lookup', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    const params = new URL(request.url).searchParams
    const node = params.get('node')
    if (node && node !== 'project' && node !== 'resource' && node !== 'external') return fail(400, 'invalid_arguments', 'unknown node')
    return HttpResponse.json(lookup(params.get('query') ?? '', (node as MeshNodeType | null) ?? undefined))
  }),

  http.get('/api/mesh/file', async ({ request }) => {
    const failure = await guard()
    if (failure) return failure
    if (scope() === 'broker') return fail(404, 'mesh_file_local_only')
    const params = new URL(request.url).searchParams
    const selected = checkout(params.get('project'), params.get('version'))
    if (!selected) return fail(400, 'invalid_selection')
    const file = files[selected.key] ?? { aliases: [], provides: [], consumes: [], externals: [] }
    return HttpResponse.json({ format: 'graphit.mesh.file/v1', system: { id: selected.project.id, name: selected.project.name }, version: selected.version, mesh: file, file: '.graphit/mesh.yaml' })
  }),

  http.post('/api/mesh/save', ({ request }) => write(request, save)),
  http.post('/api/mesh/delete', ({ request }) => write(request, (file, _own, input) => remove(file, input))),
]
