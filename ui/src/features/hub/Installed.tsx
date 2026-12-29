import { useState } from 'react'
import { Link, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { BookOpenText, Boxes, Eye, Library, MoreHorizontal, RefreshCw, Trash2, Unlink } from 'lucide-react'
import { agentOf, isContext, useHubActions, useInstalledFile, useInstalledFiles, useInstalledLibraries, useProjectScope, type ContextRef, type Scope, type UpdateAll } from '@/api/hub'
import type { InstalledFile, InstalledLibrary } from '@/api/schemas'
import { SectionTitle } from '@/components/page'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Sheet } from '@/components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { useIsMobile } from '@/lib/use-media'
import { ContextReader } from './ContextReader'
import { FileView } from './FileView'
import { AskLive, KindBadge, KindIcon } from './kinds'
import { MCP_SERVER_FILE, previewFile } from './lib'

type Where = 'project' | 'machine'
const fileKey = (f: InstalledFile) => JSON.stringify([f.artifact_type, f.id, f.version, f.producer, f.target])
const nameOf = (entry: { display: { name: string } | null; id: string }) => entry.display?.name ?? entry.id

/**
 * Installed: one view of what agents get from the Hub. Files (skills, commands, agents, rules…)
 * for this project or this machine's cache, with update, remove, forget and a look at their
 * files; and the code indexes, docs and languages installed on this machine, readable here.
 */
export function Installed() {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const where: Where = params.get('where') === 'machine' ? 'machine' : 'project'
  const project = useProjectScope()
  const scope: Scope | undefined = where === 'machine' ? { kind: 'global_cache' } : project

  return (
    <div className="grid gap-8">
      <section aria-labelledby="hub-installed-files" className="grid gap-3">
        <div>
          <SectionTitle
            id="hub-installed-files"
            action={
              <Segmented value={where} onValueChange={(value) => setParams(value === 'machine' ? { where: value } : {}, { replace: true })} aria-label={t('hub.installed.where')}>
                <SegmentedItem value="project">{t('hub.installed.thisProject')}</SegmentedItem>
                <SegmentedItem value="machine">{t('hub.installed.thisMachine')}</SegmentedItem>
              </Segmented>
            }
          >
            {t('hub.installed.files')}
          </SectionTitle>
          <p className="text-sm text-fg-muted">{where === 'machine' ? t('hub.installed.machineHint') : t('hub.installed.filesHint')}</p>
        </div>
        <Files scope={scope} />
      </section>
      <Libraries />
    </div>
  )
}

function Files({ scope }: { scope: Scope | undefined }) {
  const { t } = useTranslation()
  const files = useInstalledFiles(scope)
  const actions = useHubActions(scope)
  const toast = useToast()
  const [confirm, setConfirm] = useState<{ file: InstalledFile; action: 'remove' | 'forget' } | null>(null)
  const [preview, setPreview] = useState<string | null>(null)
  const agentLabel = (file: InstalledFile) =>
    agentOf(file) ? t(`hub.bindings.${agentOf(file)}`, { defaultValue: agentOf(file) }) : t('hub.installed.allAgents')

  if (!scope) {
    return (
      <Card>
        <ProjectGate compact>
          <EmptyState compact icon={<Boxes />} title={t('hub.installed.noProject')} />
        </ProjectGate>
      </Card>
    )
  }
  if (files.isPending) return <SkeletonList rows={3} label={t('common.loading')} />
  if (files.isError) return <ErrorState message={errorMessage(files.error, t)} onRetry={() => void files.refetch()} retrying={files.isFetching} />
  const entries = files.data.entries
  // Update all reaches files installed from the Hub; files installed from this project have no newer release.
  const fromHub = entries.filter((f) => f.source_origin === 'HubCache')
  const bindings = [...new Set(fromHub.flatMap((f) => agentOf(f) ?? []))]

  const reportAll = (result: UpdateAll) => {
    const done = result.items.filter((i) => i.status === 'ok').length
    const failed = result.items.filter((i) => i.status === 'error').map((i) => i.id)
    toast(
      result.items.length === 0
        ? { tone: 'info', title: t('hub.installed.nothingToUpdate') }
        : result.status === 'ok'
        ? { tone: 'success', title: t('hub.installed.allUpdated', { count: done }) }
        : { tone: 'danger', title: t('hub.installed.allPartial', { done, total: result.items.length }), description: t('hub.installed.allFailed', { names: failed.join(', ') }) },
    )
  }
  const updateAll = (binding?: string) =>
    actions.updateAll.mutate(binding, {
      onSuccess: reportAll,
      onError: (error) => toast({ tone: 'danger', title: t('hub.installed.updateFailed'), description: errorMessage(error, t) }),
    })

  return (
    <>
      {entries.length === 0 ? (
        <Card>
          <EmptyState
            compact
            icon={<Boxes />}
            title={scope.kind === 'global_cache' ? t('hub.installed.noCache') : t('hub.installed.noFiles')}
            action={
              <Button asChild size="sm">
                <Link to="/hub/catalog">{t('hub.find.browse')}</Link>
              </Button>
            }
          >
            {t('hub.installed.noFilesBody')}
          </EmptyState>
        </Card>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <span className="flex-1 text-sm text-fg-muted">{t('hub.installed.count', { count: entries.length })}</span>
            {scope.kind === 'global_cache' ? (
              <Button size="sm" variant="secondary" disabled={actions.updateAll.isPending || fromHub.length === 0} onClick={() => updateAll()}>
                <RefreshCw />
                {t('hub.installed.updateAll')}
              </Button>
            ) : (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button size="sm" variant="secondary" disabled={actions.updateAll.isPending || bindings.length === 0}>
                    <RefreshCw />
                    {actions.updateAll.isPending ? t('hub.installed.updating') : t('hub.installed.updateAll')}
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent>
                  <DropdownMenuLabel>{t('hub.installed.updateAllFor')}</DropdownMenuLabel>
                  {bindings.map((b) => (
                    <DropdownMenuItem key={b} onSelect={() => updateAll(b)}>
                      {t(`hub.bindings.${b}`, { defaultValue: b })}
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
          <Card>
            <ul className="divide-y" aria-label={t('hub.installed.files')} aria-busy={files.isFetching}>
              {entries.map((file) => {
                const key = fileKey(file)
                const open = preview === key
                return (
                  <li key={key} className="grid gap-3 px-4 py-3">
                    <div className="flex flex-wrap items-center gap-3">
                      <KindIcon kind={file.artifact_type} className="size-4 shrink-0 text-fg-subtle" />
                      <span className="min-w-0 flex-1 basis-48">
                        <span className="flex flex-wrap items-center gap-2">
                          <span className="font-medium">{nameOf(file)}</span>
                          <KindBadge kind={file.artifact_type} />
                          <span className="font-mono text-xs text-fg-muted">{file.version}</span>
                          {file.source_origin !== 'HubCache' && <Badge tone="warning">{t('hub.installed.fromProject')}</Badge>}
                          <OwnerBadges file={file} />
                        </span>
                        <span className="mt-0.5 block text-sm text-fg-muted">
                          {file.artifact_type === 'hook' ? t('hub.installed.forCheckout') : t('hub.installed.forAgent', { agent: agentLabel(file) })}
                          {file.display?.description ? ` · ${file.display.description}` : ''}
                        </span>
                      </span>
                      <span className="flex flex-wrap gap-1">
                        <Button size="sm" variant="ghost" aria-expanded={open} onClick={() => setPreview(open ? null : key)}>
                          <Eye />
                          {open ? t('hub.installed.hideFiles') : t('hub.installed.showFiles')}
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={actions.update.isPending || file.source_origin !== 'HubCache'}
                          onClick={() =>
                            actions.update.mutate(file, {
                              onSuccess: (outcome) =>
                                toast({ tone: 'success', title: t('hub.installed.updated'), description: t('hub.installed.updatedTo', { name: nameOf(file), version: String(outcome.version ?? file.version) }) }),
                              onError: (error) => toast({ tone: 'danger', title: t('hub.installed.updateFailed'), description: errorMessage(error, t) }),
                            })
                          }
                        >
                          <RefreshCw />
                          {t('hub.installed.update')}
                        </Button>
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button size="icon-sm" variant="ghost" aria-label={t('hub.installed.more', { name: nameOf(file) })}>
                              <MoreHorizontal />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent>
                            <DropdownMenuItem onSelect={() => setConfirm({ file, action: 'forget' })}>
                              <Unlink />
                              {t('hub.installed.forget')}
                            </DropdownMenuItem>
                            <DropdownMenuSeparator />
                            <DropdownMenuItem onSelect={() => setConfirm({ file, action: 'remove' })} className="text-danger">
                              <Trash2 />
                              {t('hub.installed.remove')}
                            </DropdownMenuItem>
                          </DropdownMenuContent>
                        </DropdownMenu>
                      </span>
                    </div>
                    {file.artifact_type === 'power' && <PowerMembers power={file} entries={entries} />}
                    {open && <InstalledPreview file={file} scope={scope} />}
                  </li>
                )
              })}
            </ul>
          </Card>
        </>
      )}
      {confirm && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setConfirm(null)}
          title={confirm.action === 'remove' ? t('hub.installed.removeTitle', { name: nameOf(confirm.file) }) : t('hub.installed.forgetTitle', { name: nameOf(confirm.file) })}
          impact={
            confirm.action === 'remove'
              ? t(
                  scope.kind === 'global_cache'
                    ? 'hub.installed.removeCacheImpact'
                    : confirm.file.source_origin === 'HubCache'
                      ? 'hub.installed.removeImpact'
                      : 'hub.installed.removeLocalImpact',
                  { agent: agentLabel(confirm.file) },
                )
              : t('hub.installed.forgetImpact', { agent: agentLabel(confirm.file) })
          }
          confirmLabel={confirm.action === 'remove' ? t('hub.installed.remove') : t('hub.installed.forget')}
          pending={actions[confirm.action].isPending}
          onConfirm={() =>
            actions[confirm.action].mutate(confirm.file, {
              onSuccess: () => {
                toast({ tone: 'success', title: confirm.action === 'remove' ? t('hub.installed.removed') : t('hub.installed.forgotten'), description: nameOf(confirm.file) })
                setConfirm(null)
              },
              onError: (error) =>
                toast({ tone: 'danger', title: confirm.action === 'remove' ? t('hub.installed.removeFailed') : t('hub.installed.forgetFailed'), description: errorMessage(error, t) }),
            })
          }
        />
      )}
    </>
  )
}

/** Why an installation stays besides you: the Broker, or the powers that list it. */
function OwnerBadges({ file }: { file: InstalledFile }) {
  const { t } = useTranslation()
  return (
    <>
      {file.owners.map((owner) =>
        owner.kind === 'broker' ? (
          <Badge key="broker" tone="info">
            {t('hub.installed.requiredByBroker')}
          </Badge>
        ) : owner.kind === 'power' ? (
          <Badge key={`${owner.producer}/${owner.id}@${owner.binding}`} tone="neutral">
            {t('hub.installed.partOfPower', { name: owner.id })}
          </Badge>
        ) : null,
      )}
    </>
  )
}

/** The installed members of a power: the entries that list it among their owners. */
function PowerMembers({ power, entries }: { power: InstalledFile; entries: InstalledFile[] }) {
  const { t } = useTranslation()
  const binding = agentOf(power)
  const members = entries.filter((entry) =>
    entry.owners.some((owner) => owner.kind === 'power' && owner.producer === power.producer && owner.id === power.id && owner.binding === binding),
  )
  return (
    <div className="grid gap-1 ps-7 text-sm">
      <span className="text-fg-muted">{t('hub.installed.members', { count: members.length })}</span>
      {members.length > 0 && (
        <ul className="flex flex-wrap gap-1.5" aria-label={t('hub.installed.membersOf', { name: nameOf(power) })}>
          {members.map((member) => (
            <li key={fileKey(member)} className="flex items-center gap-1">
              <KindBadge kind={member.artifact_type} />
              <span className="font-mono text-xs">
                {member.id}@{member.version}
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function InstalledPreview({ file, scope }: { file: InstalledFile; scope: Scope }) {
  const [chosen, setPath] = useState<string>()
  // An MCP server artifact opens its program; the same read serves the preview once it is open.
  const server = useInstalledFile(file.artifact_type === 'mcp' ? file : undefined, scope, MCP_SERVER_FILE)
  const path = chosen ?? previewFile(file.artifact_type, file.id, server) ?? MCP_SERVER_FILE
  const read = useInstalledFile(file, scope, path)
  return <FileView key={path} path={path} onPath={setPath} read={read} />
}

function Libraries() {
  const { t } = useTranslation()
  const mobile = useIsMobile()
  const libraries = useInstalledLibraries()
  const [reading, setReading] = useState<InstalledLibrary | null>(null)
  const context: ContextRef | undefined =
    reading && isContext(reading.artifact_type) ? { kind: reading.artifact_type, id: reading.id, version: reading.version } : undefined

  return (
    <section aria-labelledby="hub-libraries" className="grid gap-3">
      <div>
        <SectionTitle id="hub-libraries">{t('hub.installed.libraries')}</SectionTitle>
        <p className="text-sm text-fg-muted">{t('hub.installed.librariesHint')}</p>
      </div>
      {libraries.isPending ? (
        <SkeletonList rows={3} label={t('common.loading')} />
      ) : libraries.isError ? (
        <ErrorState message={errorMessage(libraries.error, t)} onRetry={() => void libraries.refetch()} retrying={libraries.isFetching} />
      ) : libraries.data.entries.length === 0 ? (
        <Card>
          <EmptyState compact icon={<Library />} title={t('hub.installed.noLibraries')}>
            {t('hub.installed.noLibrariesBody')}
          </EmptyState>
        </Card>
      ) : (
        <Card>
          <ul className="divide-y" aria-label={t('hub.installed.libraries')}>
            {libraries.data.entries.map((library) => (
              <li key={`${library.artifact_type}:${library.id}:${library.version}`} className="flex flex-wrap items-center gap-3 px-4 py-3">
                <KindIcon kind={library.artifact_type} className="size-4 shrink-0 text-fg-subtle" />
                <span className="min-w-0 flex-1 basis-48">
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="font-medium">{nameOf(library)}</span>
                    <KindBadge kind={library.artifact_type} />
                    <span className="font-mono text-xs text-fg-muted">{library.version}</span>
                  </span>
                  {library.display?.description && <span className="mt-0.5 block text-sm text-fg-muted">{library.display.description}</span>}
                </span>
                {isContext(library.artifact_type) && (
                  <span className="flex flex-wrap gap-1">
                    <AskLive variant="ghost" release={{ kind: library.artifact_type, id: library.id, version: library.version, provider: library.provider, producer: library.producer }} />
                    <Button size="sm" variant="secondary" onClick={() => setReading(library)}>
                      <BookOpenText />
                      {library.artifact_type === 'ast' ? t('hub.read.openCode') : t('hub.read.openDocs')}
                    </Button>
                  </span>
                )}
              </li>
            ))}
          </ul>
        </Card>
      )}
      {reading && context && (
        <Sheet
          open
          onOpenChange={(open) => !open && setReading(null)}
          title={nameOf(reading)}
          description={context.kind === 'ast' ? t('hub.read.codeTitle') : t('hub.read.docsTitle')}
          mobile={mobile}
          className="sm:max-w-2xl"
        >
          <div className="grid min-h-0 flex-1 content-start gap-3 overflow-y-auto p-4 scrollbar-thin">
            <div>
              <AskLive release={{ kind: reading.artifact_type, id: reading.id, version: reading.version, provider: reading.provider, producer: reading.producer }} />
            </div>
            <ContextReader context={context} />
          </div>
        </Sheet>
      )}
    </section>
  )
}
