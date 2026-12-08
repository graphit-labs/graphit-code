import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { BookOpenText, ChevronDown, Download, EyeOff, RefreshCw, Terminal } from 'lucide-react'
import { agentOf, isContext, useHubActions, useHubProvider, useProjectScope, usePublish, useRemoteFile, type Listing } from '@/api/hub'
import { useFeature } from '@/api/queries'
import type { InstalledFile, InstalledLibrary } from '@/api/schemas'
import { Markdown } from '@/components/markdown'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { CopyButton } from '@/components/ui/copy-button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { ContextReader } from './ContextReader'
import { FileView } from './FileView'
import { AskLive, BindingSelect, KindBadge } from './kinds'
import { MCP_SERVER_FILE, POWER_MANIFEST, powerMembers, previewFile, publishError, useBinding, type Installed } from './lib'

/**
 * One shared artifact: what it is, its versions, and the two ways to use it. Code indexes and
 * docs are read right here, straight from the Broker; other kinds preview their files and
 * install for one of your agents. The publishing project can also unpublish it.
 */
export function ArtifactDetail({ listing, installed }: { listing: Listing; installed: Installed }) {
  const { t } = useTranslation()
  const [picked, setVersion] = useState(listing.latest ?? listing.versions[0] ?? '')
  // A version unpublished while open falls back to what the catalogue still has.
  const version = listing.versions.includes(picked) ? picked : (listing.latest ?? listing.versions[0] ?? '')
  const scope = useProjectScope()
  const own = scope?.project_id === listing.producer
  const context = isContext(listing.artifact_type)

  return (
    <article className="grid min-w-0 gap-4" aria-labelledby="hub-artifact-title">
      <Card className="grid gap-3 p-4">
        <div className="flex flex-wrap items-start gap-x-3 gap-y-2">
          <div className="min-w-0 flex-1 basis-56">
            <div className="mb-1 flex flex-wrap items-center gap-2">
              <KindBadge kind={listing.artifact_type} />
              {own && <Badge tone="accent">{t('hub.detail.yours')}</Badge>}
            </div>
            <h2 id="hub-artifact-title" className="text-lg font-semibold tracking-tight">
              {listing.name}
            </h2>
            <p className="text-sm text-fg-muted">
              {t('hub.detail.by', { publisher: listing.publisher })}
              {listing.author && listing.author !== listing.publisher ? ` · ${listing.author}` : ''}
            </p>
            <p className="mt-0.5 flex min-w-0 items-center gap-1 font-mono text-xs text-fg-subtle">
              <span className="truncate">{listing.id}</span>
              <CopyButton value={listing.id} label={t('hub.detail.copyId')} />
            </p>
          </div>
          {own && <Unpublish listing={listing} version={version} />}
        </div>
        {listing.description && <Markdown className="text-sm">{listing.description}</Markdown>}
        {listing.tags.length > 0 && (
          <div className="flex flex-wrap gap-1">
            {listing.tags.map((tag) => (
              <Badge key={tag}>#{tag}</Badge>
            ))}
          </div>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Label htmlFor="hub-version" className="text-sm text-fg-muted">
            {t('hub.detail.version')}
          </Label>
          <Select value={version} onValueChange={setVersion}>
            <SelectTrigger id="hub-version" className="h-8 w-44 pointer-coarse:h-11">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {listing.versions.map((v) => (
                <SelectItem key={v} value={v}>
                  {v === listing.latest ? t('hub.detail.latestVersion', { version: v }) : v}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <span className="text-sm text-fg-subtle">{t('hub.detail.versions', { count: listing.versions.length })}</span>
        </div>
      </Card>

      {context ? (
        <>
          <section aria-labelledby="hub-read-title" className="grid gap-3">
            <div className="flex flex-wrap items-start gap-x-3 gap-y-2">
              <div className="min-w-0 flex-1 basis-56">
                <h3 id="hub-read-title" className="flex items-center gap-2 font-semibold">
                  <BookOpenText aria-hidden className="size-4 text-fg-subtle" />
                  {listing.artifact_type === 'ast' ? t('hub.read.codeTitle') : t('hub.read.docsTitle')}
                </h3>
                <p className="text-sm text-fg-muted">{t('hub.read.inPlace')}</p>
              </div>
              <AskPublished listing={listing} version={version} installed={installed.library(listing)} />
            </div>
            <ReadPublished listing={listing} version={version} />
          </section>
          <InstallContext listing={listing} version={version} installed={installed.library(listing)} />
        </>
      ) : (
        <>
          <InstallFile listing={listing} version={version} installed={installed.files(listing)} />
          <section aria-labelledby="hub-files-title" className="grid gap-2">
            <h3 id="hub-files-title" className="font-semibold">
              {t('hub.preview.title')}
            </h3>
            <RemotePreview listing={listing} version={version} />
          </section>
        </>
      )}
    </article>
  )
}

/** Live search over the chosen version: the installed copy when it is this one, else read where it is published. */
function AskPublished({ listing, version, installed }: { listing: Listing; version: string; installed: InstalledLibrary | undefined }) {
  const { t } = useTranslation()
  const provider = useHubProvider()
  const live = useFeature('live')
  if (!live || !provider || !version) return null
  return (
    <div className="grid max-w-sm gap-1">
      <div>
        <AskLive release={{ kind: listing.artifact_type, id: listing.id, version, provider, producer: listing.producer }} />
      </div>
      <p className="text-xs text-fg-muted">{installed?.version === version ? t('hub.read.askLiveHint', { version }) : t('hub.read.askLivePublishedHint', { version })}</p>
    </div>
  )
}

function ReadPublished({ listing, version }: { listing: Listing; version: string }) {
  const provider = useHubProvider()
  if (!provider || !version || !isContext(listing.artifact_type)) return null
  return (
    <ContextReader
      key={version}
      context={{ kind: listing.artifact_type, id: listing.id, version, published: { provider, producer: listing.producer } }}
    />
  )
}

/** Contexts install for every project with the CLI; reading them here needs nothing installed. */
function InstallContext({ listing, version, installed }: { listing: Listing; version: string; installed: InstalledLibrary | undefined }) {
  const { t } = useTranslation()
  const provider = useHubProvider()
  const command = `graphit hub install-native --provider ${provider ?? '<provider>'} --producer ${listing.producer} --kind ${listing.artifact_type} --id ${listing.id} --version ${version}`
  return (
    <Card className="grid gap-2 p-4">
      <h3 className="flex items-center gap-2 font-semibold">
        <Terminal aria-hidden className="size-4 text-fg-subtle" />
        {installed ? t('hub.detail.contextInstalled') : t('hub.detail.contextInstall')}
      </h3>
      <p className="text-sm text-fg-muted">{t('hub.detail.contextInstallBody')}</p>
      <div className="flex min-w-0 items-start gap-1 rounded-md bg-surface-2 px-3 py-2">
        <code className="min-w-0 flex-1 break-all font-mono text-xs">{command}</code>
        <CopyButton value={command} label={t('hub.detail.copyCommand')} />
      </div>
    </Card>
  )
}

function InstallFile({ listing, version, installed }: { listing: Listing; version: string; installed: InstalledFile[] }) {
  const { t } = useTranslation()
  const scope = useProjectScope()
  const [binding, setBinding] = useBinding()
  const { install, update } = useHubActions(scope)
  const toast = useToast()
  const current = installed.find((f) => agentOf(f) === binding)
  const behind = current && listing.latest && current.version !== listing.latest
  return (
    <Card className="grid gap-3 p-4">
      <div>
        <h3 className="font-semibold">{t('hub.install.title')}</h3>
        <p className="text-sm text-fg-muted">{t('hub.install.body')}</p>
      </div>
      {installed.length > 0 && (
        <ul className="grid gap-1 text-sm" aria-label={t('hub.install.where')}>
          {installed.map((f) => (
            <li key={JSON.stringify(f.target)} className="flex flex-wrap items-center gap-2">
              <Badge tone="success">{t('hub.install.installedVersion', { version: f.version })}</Badge>
              <span className="text-fg-muted">
                {agentOf(f) ? t('hub.install.forAgent', { agent: t(`hub.bindings.${agentOf(f)}`, { defaultValue: agentOf(f) }) }) : t('hub.install.machineCache')}
              </span>
            </li>
          ))}
        </ul>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Label htmlFor="hub-install-agent" className="text-sm text-fg-muted">
          {t('hub.install.for')}
        </Label>
        <BindingSelect id="hub-install-agent" value={binding} onChange={setBinding} />
        {current && !behind ? (
          <Badge tone="success">{t('hub.install.upToDate')}</Badge>
        ) : current && behind ? (
          <Button
            size="sm"
            variant="primary"
            disabled={update.isPending}
            onClick={() =>
              update.mutate(current, {
                onSuccess: () => toast({ tone: 'success', title: t('hub.installed.updated'), description: listing.name }),
                onError: (error) => toast({ tone: 'danger', title: t('hub.installed.updateFailed'), description: errorMessage(error, t) }),
              })
            }
          >
            <RefreshCw />
            {t('hub.install.updateTo', { version: listing.latest })}
          </Button>
        ) : (
          <Button
            size="sm"
            variant="primary"
            disabled={install.isPending || !scope || !version}
            onClick={() =>
              install.mutate(
                { listing, version, binding },
                {
                  onSuccess: () => toast({ tone: 'success', title: t('hub.install.done'), description: t('hub.install.doneBody', { name: listing.name, agent: t(`hub.bindings.${binding}`, { defaultValue: binding }) }) }),
                  onError: (error) => toast({ tone: 'danger', title: t('hub.install.failed'), description: errorMessage(error, t) }),
                },
              )
            }
          >
            <Download />
            {install.isPending ? t('hub.install.installing') : t('hub.install.action', { version })}
          </Button>
        )}
      </div>
      {!scope && <p className="text-sm text-warning">{t('hub.install.noProject')}</p>}
    </Card>
  )
}

function RemotePreview({ listing, version }: { listing: Listing; version: string }) {
  const [chosen, setPath] = useState<string>()
  // An MCP server artifact opens its program; the same read serves the preview once it is open.
  const server = useRemoteFile(listing.artifact_type === 'mcp' ? listing : undefined, version, MCP_SERVER_FILE)
  const path = chosen ?? previewFile(listing.artifact_type, listing.id, server) ?? MCP_SERVER_FILE
  const read = useRemoteFile(listing, version, path)
  return (
    <div className="grid gap-3">
      {listing.artifact_type === 'power' && <RemoteMembers listing={listing} version={version} />}
      <FileView key={path} path={path} onPath={setPath} read={read} />
    </div>
  )
}

/** What a power installs: the members its POWER.json lists, each from this publisher unless named. */
function RemoteMembers({ listing, version }: { listing: Listing; version: string }) {
  const { t } = useTranslation()
  const manifest = useRemoteFile(listing, version, POWER_MANIFEST)
  const members = manifest.data ? powerMembers(manifest.data.content.content) : null
  if (!members) return null
  return (
    <div className="grid gap-1.5 text-sm">
      <span className="font-medium">{t('hub.power.members', { count: members.length })}</span>
      <ul className="grid gap-1" aria-label={t('hub.power.membersOf', { name: listing.name })}>
        {members.map((member) => (
          <li key={`${member.producer ?? ''}:${member.artifact_type}:${member.id}`} className="flex flex-wrap items-center gap-2">
            <KindBadge kind={member.artifact_type} />
            <span className="font-mono text-xs">{member.id}</span>
            <span className="text-xs text-fg-muted">
              {member.exact ? t('hub.power.exact', { version: member.version }) : member.version === 'latest' ? t('hub.power.latest') : t('hub.power.line', { version: member.version })}
              {member.producer && member.producer !== listing.producer ? ` · ${t('hub.power.from', { producer: member.producer })}` : ''}
            </span>
          </li>
        ))}
      </ul>
    </div>
  )
}

function Unpublish({ listing, version }: { listing: Listing; version: string }) {
  const { t } = useTranslation()
  const [target, setTarget] = useState<'version' | 'artifact' | null>(null)
  const { unpublish } = usePublish()
  const toast = useToast()
  const latest = target === 'version' && version === listing.latest && listing.versions.length > 1
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button size="sm" variant="secondary">
            <EyeOff />
            {t('hub.unpublish.action')}
            <ChevronDown />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent>
          <DropdownMenuItem onSelect={() => setTarget('version')}>{t('hub.unpublish.version', { version })}</DropdownMenuItem>
          <DropdownMenuItem onSelect={() => setTarget('artifact')} className="text-danger">
            {t('hub.unpublish.all', { count: listing.versions.length })}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {target && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setTarget(null)}
          title={target === 'version' ? t('hub.unpublish.versionTitle', { name: listing.name, version }) : t('hub.unpublish.allTitle', { name: listing.name })}
          impact={
            <div className="grid gap-2">
              <p>{target === 'version' ? t('hub.unpublish.versionImpact', { version }) : t('hub.unpublish.allImpact')}</p>
              <p>{isContext(listing.artifact_type) ? t('hub.unpublish.keepsContexts') : t('hub.unpublish.keepsFiles')}</p>
              {latest && <p>{t('hub.unpublish.noLatest')}</p>}
            </div>
          }
          confirmLabel={t('hub.unpublish.confirm')}
          pending={unpublish.isPending}
          onConfirm={() =>
            unpublish.mutate(
              { listing, version: target === 'version' ? version : null },
              {
                onSuccess: (result) => {
                  toast({
                    tone: 'success',
                    title: t('hub.unpublish.done'),
                    description: result.retraction.catalog === 'removed' ? t('hub.unpublish.removed', { name: listing.name }) : t('hub.unpublish.updated', { versions: result.retraction.targeted_versions.join(', ') }),
                  })
                  setTarget(null)
                },
                onError: (error) => toast({ tone: 'danger', title: t('hub.unpublish.failed'), description: publishError(error, t) }),
              },
            )
          }
        />
      )}
    </>
  )
}
