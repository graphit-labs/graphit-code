import { useMemo, useState } from 'react'
import { isContext, useInstalledFiles, useInstalledLibraries, useProjectScope, type Listing } from '@/api/hub'
import { NATIVE_BINDINGS, type NativeBinding } from '@/api/schemas'
import type { TFunction } from 'i18next'
import { ApiError } from '@/api/client'
import { errorMessage } from '@/lib/errors'
import { storage, store } from '@/lib/utils'

/* Hub helpers shared by its views. */

/** The file most artifacts of a kind are written around; the reader can type any other path. */
export function mainFile(kind: string, id: string): string {
  const base = id.split('/').pop() ?? id
  return kind === 'skill' ? 'SKILL.md' : kind === 'mcp' ? 'mcp.json' : kind === 'power' ? POWER_MANIFEST : kind === 'hook' ? base : `${base}.md`
}

/** The program of an MCP server artifact, a folder with `server.py` and its lock (`graphit mcp run`). */
export const MCP_SERVER_FILE = 'server.py'

/**
 * The file a preview opens first: `mainFile`, except that an MCP artifact opens its
 * `server.py` when it has one and its `mcp.json` otherwise. `server` is the read of `server.py`
 * (only asked for an MCP artifact); while it runs the answer is undefined.
 */
export function previewFile(kind: string, id: string, server: { isSuccess: boolean; isError: boolean }): string | undefined {
  if (kind !== 'mcp' || server.isError) return mainFile(kind, id)
  return server.isSuccess ? MCP_SERVER_FILE : undefined
}

/** A power's one file: the artifacts it installs together. */
export const POWER_MANIFEST = 'POWER.json'

/** Git events a hook artifact may be named for (graphit_core::git_hooks::Event). */
export const GIT_EVENTS = [
  'applypatch-msg', 'pre-applypatch', 'post-applypatch', 'pre-commit', 'pre-merge-commit', 'prepare-commit-msg', 'commit-msg',
  'post-commit', 'pre-rebase', 'post-checkout', 'post-merge', 'pre-push', 'pre-receive', 'update', 'proc-receive', 'post-receive',
  'post-update', 'reference-transaction', 'push-to-checkout', 'pre-auto-gc', 'post-rewrite', 'sendemail-validate', 'fsmonitor-watchman',
  'p4-changelist', 'p4-prepare-changelist', 'p4-post-changelist', 'p4-pre-submit', 'post-index-change',
] as const

/**
 * A hook artifact's file name, the last segment of its id: `<name>.<event>.sh` (a shell script)
 * or `<name>.<event>.md` (instructions the default agent checks). Events that speak a protocol
 * with Git take no `.md` hook.
 */
export function hookName(id: string): { event: string; runner: 'shell' | 'agent' } | null {
  const base = id.split('/').pop() ?? id
  const match = /^(.+)\.([a-z0-9-]+)\.(sh|md)$/.exec(base)
  if (!match || !match[1] || match[1].startsWith('.')) return null
  const event = match[2]!
  if (!(GIT_EVENTS as readonly string[]).includes(event)) return null
  const runner = match[3] === 'sh' ? 'shell' : 'agent'
  if (runner === 'agent' && (event === 'proc-receive' || event === 'fsmonitor-watchman')) return null
  return { event, runner }
}

/** One member of a power, as its manifest lists it. */
export type PowerMember = { producer?: string; artifact_type: string; id: string; version: string; exact: boolean }

/** The members of a POWER.json, or null when it does not read as one. */
export function powerMembers(text: string): PowerMember[] | null {
  try {
    const manifest = JSON.parse(text) as { v?: unknown; artifacts?: unknown }
    if (manifest.v !== 1 || !Array.isArray(manifest.artifacts)) return null
    return manifest.artifacts.filter(
      (m): m is PowerMember => !!m && typeof m === 'object' && typeof m.artifact_type === 'string' && typeof m.id === 'string' && typeof m.version === 'string',
    )
  } catch {
    return null
  }
}

const BINDING_KEY = 'graphit.hub.binding'

/** The agent installs are written for, remembered between visits. */
export function useBinding() {
  const [binding, setBinding] = useState<NativeBinding>(() => {
    const saved = storage(BINDING_KEY) as NativeBinding | null
    return saved && NATIVE_BINDINGS.includes(saved) ? saved : 'claude'
  })
  return [
    binding,
    (value: NativeBinding) => {
      store(BINDING_KEY, value)
      setBinding(value)
    },
  ] as const
}

/** One Hub release to search with Live. With `provider` and `producer` it is read where it is published. */
export type LiveRelease = { kind: string; id: string; version: string; provider?: string | null; producer?: string | null }

/**
 * Live search's handoff for a release: `/live?hub=<kind>:<id>@<version>`, plus the provider and
 * producer that publish it, so Live can read it whether or not it is installed here.
 */
export function liveHref({ kind, id, version, provider, producer }: LiveRelease): string {
  const params = new URLSearchParams({ hub: `${kind}:${id}@${version}` })
  if (provider && producer) {
    params.set('provider', provider)
    params.set('producer', producer)
  }
  return `/live?${params.toString()}`
}

/** What this project and this machine already have, to mark results and offer Update. */
export type Installed = ReturnType<typeof useInstalled>

export function useInstalled() {
  const scope = useProjectScope()
  const files = useInstalledFiles(scope)
  const libraries = useInstalledLibraries()
  return useMemo(() => {
    const same = (l: { producer: string; artifact_type: string; id: string }) => (e: { producer: string; artifact_type: string; id: string }) =>
      e.producer === l.producer && e.artifact_type === l.artifact_type && e.id === l.id
    return {
      files: (l: Listing) => (files.data?.entries ?? []).filter(same(l)),
      library: (l: Listing) => (libraries.data?.entries ?? []).find(same(l)),
      has: (l: Listing) => (files.data?.entries ?? []).some(same(l)) || (libraries.data?.entries ?? []).some(same(l)),
    }
  }, [files.data, libraries.data])
}

/**
 * Publishing and unpublishing from the web need the daemon's owner to name the account a Hub
 * administrator; a refusal says so instead of a bare "no permission".
 */
export function publishError(error: unknown, t: TFunction): string {
  return error instanceof ApiError && error.status === 403 ? t('hub.share.notAdmin') : errorMessage(error, t)
}

/** The app's scrolling area keeps its offset across Hub views; a new view starts at its top. */
export function scrollMainToTop() {
  document.getElementById('main')?.scrollTo?.({ top: 0 })
}

/*
 * Branches indexed automatically from a repository: one artifact per branch and kind, id
 * `branch/<branch>`, whose versions are commit snapshots (`<sha12>`, `<sha12>-2` after a forced
 * rebuild) and whose `latest` is the branch's newest snapshot. The real branch name is in the
 * `branch:` tag (an id component the Hub refuses is encoded as `x-<base32>`), the commit in the
 * `commit:` tag of the newest publication.
 */
const BRANCH_PREFIX = 'branch/'

export const isBranch = (listing: Listing) => isContext(listing.artifact_type) && listing.id.startsWith(BRANCH_PREFIX)

export type Branch = {
  /** The shared artifact id, `branch/<component>`. */
  id: string
  producer: string
  name: string
  ast?: Listing
  knowledge?: Listing
  /** Every snapshot of either kind, newest first. */
  versions: string[]
  /** Full commit ids named by the tags, to show next to the snapshot they built. */
  commits: string[]
}

const tagged = (listing: Listing, prefix: string) => listing.tags.filter((tag) => tag.startsWith(prefix)).map((tag) => tag.slice(prefix.length))

/**
 * Both kinds list their snapshots oldest first, in publication order. They mostly share them; a
 * snapshot only one kind has goes right after the one before it in that kind.
 */
function mergeVersions(first: string[], second: string[]): string[] {
  const merged = [...first]
  second.forEach((version, index) => {
    if (merged.includes(version)) return
    merged.splice(index === 0 ? 0 : merged.indexOf(second[index - 1]!) + 1, 0, version)
  })
  return merged
}

/** One entry per branch of a publisher, by name. */
export function groupBranches(listings: Listing[]): Branch[] {
  const branches = new Map<string, Branch>()
  for (const listing of listings) {
    if (!isBranch(listing)) continue
    const key = `${listing.producer}/${listing.id}`
    const branch = branches.get(key) ?? { id: listing.id, producer: listing.producer, name: '', versions: [], commits: [] }
    branch[listing.artifact_type as 'ast' | 'knowledge'] = listing
    branches.set(key, branch)
  }
  return [...branches.values()]
    .map((branch) => {
      const kinds = [branch.knowledge, branch.ast].filter((l): l is Listing => !!l)
      return {
        ...branch,
        name: kinds.flatMap((l) => tagged(l, 'branch:'))[0] || branch.id.slice(BRANCH_PREFIX.length),
        versions: kinds.map((l) => l.versions).reduce(mergeVersions, []).reverse(),
        commits: [...new Set(kinds.flatMap((l) => tagged(l, 'commit:')))],
      }
    })
    .sort((a, b) => a.name.localeCompare(b.name))
}

/** A snapshot's full commit, when a tag names the commit it was built from. */
export function commitOf(branch: Branch, version: string): string | undefined {
  const sha = version.replace(/-\d+$/, '').toLowerCase()
  return sha.length >= 7 ? branch.commits.find((commit) => commit.toLowerCase().startsWith(sha)) : undefined
}
