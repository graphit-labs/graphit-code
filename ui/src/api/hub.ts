import { keepPreviousData, useMutation, useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import { z } from 'zod'
import { ApiError, post } from './client'
import { sessionQuery, useFeature, useSelection } from './queries'
import * as s from './schemas'

/*
 * Hub (Broker accounts): the shared catalogue, what is installed, what this project publishes,
 * and reading published code and docs straight from the Broker. Shapes follow
 * crates/graphit-app/src/browser_auth/hub_*.rs and the source_server modules they call.
 */

// ── Shapes ──────────────────────────────────────────────────────────────────

export type ArtifactKind = s.FileKind | 'ast' | 'knowledge'
export const FILE_KINDS = s.fileKind.options
/** Code indexes and docs are read in place; every other kind is files written for an agent. */
export const isContext = (kind: string): kind is 'ast' | 'knowledge' => kind === 'ast' || kind === 'knowledge'

export type Scope = { kind: 'global_cache' } | { kind: 'project'; project_id: string; project_version: string }

export const fileContent = z.object({
  source: z.enum(['remote', 'installed']),
  version: z.string(),
  content: z.object({ path: z.string(), content: z.string() }),
})
export type FileContent = z.infer<typeof fileContent>

const updateItem = z.object({
  artifact_type: z.string(),
  id: z.string(),
  producer: z.string(),
  previous_version: z.string(),
  status: z.enum(['ok', 'error', 'not_attempted']),
  code: z.string().optional(),
  outcome: z.object({ version: z.string().optional() }).passthrough().optional(),
})
export const updateAll = z.object({ status: z.enum(['ok', 'error']), operation: z.literal('update_all'), items: z.array(updateItem) })
export type UpdateAll = z.infer<typeof updateAll>

export const authoredResource = z.object({ artifact_type: z.string(), id: z.string(), version: z.string() })
export type AuthoredResource = z.infer<typeof authoredResource>
/** A hook file written in the project's `.graphit/hooks` folder, not installed from the Hub. */
export const projectHook = z.object({ file: z.string(), event: z.string(), runner: z.enum(['shell', 'agent']) })
export type ProjectHook = z.infer<typeof projectHook>
export const authoredPage = z.object({ entries: z.array(authoredResource), project_hooks: z.array(projectHook).default([]), next_cursor: z.string().nullable() })
export const authoredReview = z.object({
  entries: z.array(z.object({ path: z.string(), kind: z.enum(['File', 'Directory']), bytes: z.union([z.number(), z.string()]) })),
  next_offset: z.number().nullable(),
})
export const authoredContent = z.object({ content: z.object({ path: z.string(), content: z.string() }) })

export const publication = z.object({
  status: z.literal('published'),
  publication: z.object({ producer: z.string(), artifact_type: z.string(), id: z.string(), version: z.string() }).passthrough(),
})
export const retraction = z.object({
  status: z.literal('unpublished'),
  retraction: z.object({ targeted_versions: z.array(z.string()), desired_latest: z.string().nullish(), catalog: z.string() }).passthrough(),
})
export type Retraction = z.infer<typeof retraction>
/** Moving `latest` to an existing version: nothing is retracted. */
export const latestSet = z.object({
  status: z.literal('latest_set'),
  retraction: z.object({ desired_latest: z.string().nullish() }).passthrough(),
})

/** One artifact of the catalogue, with the publisher it came from. */
export type Listing = s.CatalogArtifact & { producer: string; publisher: string }
export const listingKey = (a: { producer: string; artifact_type: string; id: string }) => `${a.producer}/${a.artifact_type}/${a.id}`

/** A context to read: installed (id@version), or with `published` straight from the provider. */
export type ContextRef = {
  kind: 'ast' | 'knowledge'
  id: string
  version: string
  published?: { provider: string; producer: string }
}

/** FILE mutations answer 200 with `status: "error"` when the operation stopped part way. */
async function hubPost<T>(path: string, body: unknown, schema: z.ZodType<T>, signal?: AbortSignal): Promise<T> {
  const value = await post(path, body, z.unknown(), signal)
  const envelope = (value ?? {}) as { status?: unknown; error?: { code?: unknown } }
  if (envelope.status === 'error') {
    const code = typeof envelope.error?.code === 'string' ? envelope.error.code : 'hub_operation_incomplete'
    throw new ApiError(200, code)
  }
  const result = schema.safeParse(value)
  if (!result.success) {
    console.error('Unexpected response shape', path, result.error.issues)
    throw new ApiError(200, 'invalid_response')
  }
  return result.data
}

// ── Context ─────────────────────────────────────────────────────────────────

/** The Hub provider is the Broker account's own provider: nobody types it. */
export function useHubProvider(): string | undefined {
  return useQuery(sessionQuery).data?.provider
}

/** The chosen project as a Hub scope (installs, publications). */
export function useProjectScope(): Extract<Scope, { kind: 'project' }> | undefined {
  const selection = useSelection()
  return selection?.project_id && selection.project_version
    ? { kind: 'project', project_id: selection.project_id, project_version: selection.project_version }
    : undefined
}

// ── Catalogue ───────────────────────────────────────────────────────────────

const MAX_PAGES = 10

/** Every publisher on the provider (pages followed up to a bound). */
export function usePublishers() {
  const provider = useHubProvider()
  return useQuery({
    queryKey: ['hub', 'publishers', provider],
    queryFn: async ({ signal }) => {
      const projects: Array<{ id: string; name: string }> = []
      let cursor: string | null = null
      for (let page = 0; page < MAX_PAGES; page++) {
        const result: z.infer<typeof s.publishers> = await post(
          '/api/hub/remote/projects',
          { transport: 'broker', provider, limit: 100, ...(cursor ? { cursor } : {}) },
          s.publishers,
          signal,
        )
        projects.push(...result.projects)
        cursor = result.next_cursor
        if (!cursor) break
      }
      return { projects, complete: !cursor }
    },
    enabled: !!provider,
    staleTime: 60_000,
  })
}

async function publisherCatalogue(provider: string, producer: string, signal: AbortSignal) {
  const artifacts: s.CatalogArtifact[] = []
  let cursor: string | null = null
  for (let page = 0; page < MAX_PAGES; page++) {
    const result: z.infer<typeof s.catalogPage> = await post(
      '/api/hub/remote/search',
      { transport: 'broker', provider, producer, limit: 100, ...(cursor ? { cursor } : {}) },
      s.catalogPage,
      signal,
    )
    artifacts.push(...result.artifacts)
    cursor = result.next_cursor
    if (!cursor) break
  }
  return artifacts
}

/**
 * The whole catalogue across publishers: one read per publisher, merged. A publisher that fails
 * is reported without hiding the others.
 */
export function useCatalogue() {
  const provider = useHubProvider()
  const publishers = usePublishers()
  const list = publishers.data?.projects ?? []
  const reads = useQueries({
    queries: list.map((publisher) => ({
      queryKey: ['hub', 'catalogue', provider, publisher.id],
      queryFn: ({ signal }: { signal: AbortSignal }) => publisherCatalogue(provider!, publisher.id, signal),
      enabled: !!provider,
      staleTime: 30_000,
    })),
  })
  const listings: Listing[] = []
  const failed: Array<{ name: string; error: unknown }> = []
  reads.forEach((read, index) => {
    const publisher = list[index]!
    if (read.data) for (const artifact of read.data) listings.push({ ...artifact, producer: publisher.id, publisher: publisher.name })
    if (read.isError) failed.push({ name: publisher.name, error: read.error })
  })
  return {
    publishers,
    listings,
    failed,
    pending: publishers.isPending || reads.some((read) => read.isPending),
    fetching: publishers.isFetching || reads.some((read) => read.isFetching),
    refetch: () => Promise.all([publishers.refetch(), ...reads.map((read) => read.refetch())]),
  }
}

/** Free text over name, id, description, tags, publisher and author. */
export function matches(listing: Listing, text: string): boolean {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean)
  if (words.length === 0) return true
  const haystack = [listing.name, listing.id, listing.description ?? '', listing.publisher, listing.author ?? '', ...listing.tags].join(' ').toLowerCase()
  return words.every((word) => haystack.includes(word))
}

// ── Reading files ───────────────────────────────────────────────────────────

/** Read one file of a published FILE artifact without installing it. */
export function useRemoteFile(listing: Listing | undefined, version: string | undefined, path: string) {
  const provider = useHubProvider()
  return useQuery({
    queryKey: ['hub', 'content', 'remote', provider, listing && listingKey(listing), version, path],
    queryFn: ({ signal }) =>
      hubPost(
        '/api/hub/files/content',
        {
          remote: {
            selection: { transport: 'broker', provider, producer: listing!.producer, artifact_type: listing!.artifact_type, id: listing!.id, version, exact: true },
            path,
          },
        },
        fileContent,
        signal,
      ),
    enabled: !!provider && !!listing && !!version && !!path && !isContext(listing.artifact_type),
    retry: false,
  })
}

export function useInstalledFile(file: s.InstalledFile | undefined, scope: Scope | undefined, path: string) {
  return useQuery({
    queryKey: ['hub', 'content', 'installed', scope, file && [file.artifact_type, file.id, file.version, file.target], path],
    queryFn: ({ signal }) =>
      hubPost(
        '/api/hub/files/content',
        { installed: { scope, artifact_type: file!.artifact_type, id: file!.id, version: file!.version, ...bindingOf(file!), path } },
        fileContent,
        signal,
      ),
    enabled: !!file && !!scope && !!path,
    retry: false,
  })
}

// ── Installed ───────────────────────────────────────────────────────────────

export function useInstalledFiles(scope: Scope | undefined) {
  const enabled = useFeature('hub')
  return useQuery({
    queryKey: ['hub', 'files', scope],
    queryFn: ({ signal }) => post('/api/hub/installed/files', { scope, offset: 0, limit: 200 }, s.installedFiles, signal),
    enabled: enabled && !!scope,
  })
}

export function useInstalledLibraries() {
  const enabled = useFeature('hub')
  return useQuery({
    queryKey: ['hub', 'libraries'],
    queryFn: ({ signal }) => post('/api/hub/installed/native', { scope: 'global_installation', offset: 0, limit: 200 }, s.installedLibraries, signal),
    enabled,
  })
}

/**
 * The agent a project install was written for: its own folder (`native_binding`) or a folder
 * several agents share (`shared_adapter`, named after the agent it was installed for). The
 * machine cache has none.
 */
export function agentOf(file: s.InstalledFile): string | undefined {
  return file.target.kind === 'native_binding' ? file.target.binding : file.target.kind === 'shared_adapter' ? file.target.adapter : undefined
}

export function bindingOf(file: s.InstalledFile) {
  const binding = agentOf(file)
  return binding ? { binding } : {}
}

export function useHubActions(scope: Scope | undefined) {
  const provider = useHubProvider()
  const client = useQueryClient()
  const invalidate = () => client.invalidateQueries({ queryKey: ['hub'] })
  const outcome = s.hubOutcome
  return {
    install: useMutation({
      mutationFn: ({ listing, version, binding }: { listing: Listing; version: string; binding: s.NativeBinding }) =>
        hubPost(
          '/api/hub/files/install',
          {
            selection: {
              transport: 'broker',
              provider,
              producer: listing.producer,
              artifact_type: listing.artifact_type,
              id: listing.id,
              version,
              exact: version !== 'latest',
            },
            scope,
            binding,
          },
          outcome,
        ),
      onSettled: invalidate,
    }),
    // An update is an install of the latest release over the recorded one (same producer).
    update: useMutation({
      mutationFn: (file: s.InstalledFile) =>
        hubPost(
          '/api/hub/files/update',
          {
            selection: { transport: 'broker', provider, producer: file.producer, artifact_type: file.artifact_type, id: file.id, version: 'latest', exact: false },
            scope,
            ...bindingOf(file),
          },
          outcome,
        ),
      onSettled: invalidate,
    }),
    updateAll: useMutation({
      mutationFn: (binding: string | undefined) =>
        // The project scope updates one agent's files at a time; the machine cache has none.
        post('/api/hub/files/update', { scope, ...(scope?.kind === 'project' ? { binding } : {}) }, updateAll),
      onSettled: invalidate,
    }),
    remove: useMutation({
      mutationFn: (file: s.InstalledFile) =>
        hubPost('/api/hub/files/remove', { scope, artifact_type: file.artifact_type, id: file.id, version: file.version, ...bindingOf(file) }, outcome),
      onSettled: invalidate,
    }),
    forget: useMutation({
      mutationFn: (file: s.InstalledFile) =>
        hubPost('/api/hub/files/forget', { scope, artifact_type: file.artifact_type, id: file.id, version: file.version, ...bindingOf(file) }, outcome),
      onSettled: invalidate,
    }),
  }
}

// ── Publishing ──────────────────────────────────────────────────────────────

export type PublicationDraft = {
  artifact_type: ArtifactKind
  id: string
  version: string
  name: string
  description: string
  author: string
  tags: string[]
  set_latest: boolean
}

function metadata(provider: string | undefined, draft: PublicationDraft) {
  return {
    provider,
    artifact_type: draft.artifact_type,
    id: draft.id.trim(),
    version: draft.version.trim(),
    name: draft.name.trim(),
    ...(draft.description.trim() ? { description: draft.description.trim() } : {}),
    ...(draft.author.trim() ? { author: draft.author.trim() } : {}),
    ...(draft.tags.length ? { tags: draft.tags } : {}),
  }
}

/** Multipart POST: the browser sets the boundary, so this one call does not go through `post`. */
async function upload(body: FormData): Promise<z.infer<typeof publication>> {
  const response = await fetch('/api/hub/upload', { method: 'POST', headers: { Accept: 'application/json', 'X-Graphit-Request': 'ui' }, body, credentials: 'same-origin' })
  const text = await response.text()
  let value: unknown
  try {
    value = text ? JSON.parse(text) : undefined
  } catch {
    throw new ApiError(response.status, `http_${response.status}`)
  }
  if (!response.ok) {
    const error = (value as { error?: { code?: string; message?: string } } | undefined)?.error
    throw new ApiError(response.status, error?.code ?? `http_${response.status}`, error?.message)
  }
  const result = publication.safeParse(value)
  if (!result.success) throw new ApiError(response.status, 'invalid_response')
  return result.data
}

export function usePublish() {
  const provider = useHubProvider()
  const scope = useProjectScope()
  const client = useQueryClient()
  const invalidate = () => client.invalidateQueries({ queryKey: ['hub'] })
  return {
    /** Publish a FILE artifact maintained in this project (`.graphit/artifacts/...`). */
    files: useMutation({
      mutationFn: (draft: PublicationDraft) =>
        post(
          '/api/hub/files/publish',
          { project_id: scope!.project_id, project_version: scope!.project_version, publication: { ...metadata(provider, draft), set_latest: draft.set_latest } },
          publication,
        ),
      onSettled: invalidate,
    }),
    /** Upload a package: a .zip for FILE kinds, an exported .ast or .knowledge file for contexts. */
    upload: useMutation({
      mutationFn: ({ draft, file }: { draft: PublicationDraft; file: File }) => {
        const body = new FormData()
        const base = metadata(provider, draft)
        const publicationMetadata = isContext(draft.artifact_type) ? { ...base, format: 'native' } : { ...base, format: 'file', set_latest: draft.set_latest }
        body.append('metadata', JSON.stringify({ project_id: scope!.project_id, project_version: scope!.project_version, publication: publicationMetadata }))
        body.append('file', file)
        return upload(body)
      },
      onSettled: invalidate,
    }),
    unpublish: useMutation({
      mutationFn: ({ listing, version }: { listing: Listing; version: string | null }) =>
        post(
          '/api/hub/unpublish',
          {
            provider,
            producer: listing.producer,
            artifact_type: listing.artifact_type,
            id: listing.id,
            target: version ? { kind: 'version', version } : { kind: 'artifact' },
          },
          retraction,
        ),
      onSettled: invalidate,
    }),
    /**
     * Point `latest` of several artifacts at one existing version, one after the other (a branch's
     * docs before its code index, the order the indexer publishes them in).
     */
    setLatest: useMutation({
      mutationFn: async ({ listings, version }: { listings: Listing[]; version: string }) => {
        const results: Array<z.infer<typeof latestSet>> = []
        for (const listing of listings) {
          results.push(
            await post(
              '/api/hub/unpublish',
              { provider, producer: listing.producer, artifact_type: listing.artifact_type, id: listing.id, target: { kind: 'latest', version } },
              latestSet,
            ),
          )
        }
        return results
      },
      onSettled: invalidate,
    }),
  }
}

/** Resources this project maintains under `.graphit/artifacts`, ready to publish or install. */
export function useAuthored() {
  const scope = useProjectScope()
  return useQuery({
    queryKey: ['hub', 'authored', scope],
    queryFn: ({ signal }) => hubPost('/api/hub/authored/list', { project_id: scope!.project_id, project_version: scope!.project_version, limit: 100 }, authoredPage, signal),
    enabled: !!scope,
  })
}

export function useAuthoredReview(resource: AuthoredResource | undefined) {
  const scope = useProjectScope()
  return useQuery({
    queryKey: ['hub', 'authored', scope, 'review', resource],
    queryFn: ({ signal }) =>
      hubPost('/api/hub/authored/review', { project_id: scope!.project_id, project_version: scope!.project_version, ...resource!, limit: 200 }, authoredReview, signal),
    enabled: !!scope && !!resource,
  })
}

export function useAuthoredContent(resource: AuthoredResource | undefined, path: string | undefined) {
  const scope = useProjectScope()
  return useQuery({
    queryKey: ['hub', 'authored', scope, 'content', resource, path],
    queryFn: ({ signal }) =>
      hubPost('/api/hub/authored/content', { project_id: scope!.project_id, project_version: scope!.project_version, ...resource!, path }, authoredContent, signal),
    enabled: !!scope && !!resource && !!path,
  })
}

/** Install a resource of this project for one agent, without publishing it. */
export function useInstallLocal() {
  const scope = useProjectScope()
  const client = useQueryClient()
  return useMutation({
    mutationFn: ({ resource, binding }: { resource: AuthoredResource; binding: s.NativeBinding }) =>
      hubPost(
        '/api/hub/authored/install',
        { source: { project_id: scope!.project_id, project_version: scope!.project_version, ...resource }, scope, binding },
        s.hubOutcome,
      ),
    onSettled: () => client.invalidateQueries({ queryKey: ['hub'] }),
  })
}

// ── Reading code and docs in place ──────────────────────────────────────────

function sourceOf(ref: ContextRef) {
  return { id: ref.id, version: ref.version, ...(ref.published ? { published: ref.published } : {}) }
}

function knowledgeInput(ref: ContextRef) {
  return { source: { kind: 'imported_knowledge', artifact: { id: ref.id, version: ref.version } }, ...(ref.published ? { published: ref.published } : {}) }
}

export function useContextCodeSearch(ref: ContextRef | undefined, text: string) {
  const query = text.trim()
  return useQuery({
    queryKey: ['hub', 'read', ref, 'code', query],
    queryFn: ({ signal }) => post('/api/ast/imported/search', { source: sourceOf(ref!), search: { query, mode: 'fts', k: 30 } }, s.astSearch, signal),
    enabled: !!ref && ref.kind === 'ast' && query.length > 0,
    placeholderData: keepPreviousData,
  })
}

export function useContextSource(ref: ContextRef | undefined, entity: s.Entity | undefined) {
  return useQuery({
    queryKey: ['hub', 'read', ref, 'source', entity?.path],
    queryFn: ({ signal }) => post('/api/ast/imported/source', { source: sourceOf(ref!), input: { path: entity!.path } }, s.astSource, signal),
    enabled: !!ref && !!entity,
  })
}

export function useContextDocHeads(ref: ContextRef | undefined) {
  return useQuery({
    queryKey: ['hub', 'read', ref, 'heads'],
    queryFn: ({ signal }) => post('/api/knowledge/imported/heads', { input: knowledgeInput(ref!) }, s.knowledgeHeads, signal),
    enabled: !!ref && ref.kind === 'knowledge',
    select: (data) => ({ state: data.native.state, heads: data.native.heads ?? [] }),
  })
}

export function useContextDocSearch(ref: ContextRef | undefined, text: string) {
  const query = text.trim()
  return useQuery({
    queryKey: ['hub', 'read', ref, 'docs', query],
    queryFn: ({ signal }) =>
      post('/api/knowledge/imported/search', { input: { ...knowledgeInput(ref!), search: { query, mode: 'fts', page_size: 20, preview: true } } }, s.knowledgeSearch, signal),
    enabled: !!ref && ref.kind === 'knowledge' && query.length > 0,
    placeholderData: keepPreviousData,
    select: (data) => data.native.hits ?? [],
  })
}

export function useContextDocPage(ref: ContextRef | undefined, slug: string | undefined) {
  return useQuery({
    queryKey: ['hub', 'read', ref, 'page', slug],
    queryFn: ({ signal }) => post('/api/knowledge/imported/page', { input: { ...knowledgeInput(ref!), slug } }, s.knowledgePage, signal),
    enabled: !!ref && ref.kind === 'knowledge' && !!slug,
    select: (data) => data.native.page,
  })
}
