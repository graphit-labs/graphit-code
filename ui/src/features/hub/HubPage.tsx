import { useDeferredValue, useState } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Boxes, Download, Library, PackageSearch, RefreshCw, Search, Trash2, Users } from 'lucide-react'
import { useCatalog, useHubActions, useInstalledFiles, useInstalledLibraries, usePublishers } from '@/api/queries'
import { NATIVE_BINDINGS, type CatalogArtifact, type InstalledFile, type NativeBinding } from '@/api/schemas'
import { Page, PageHeader } from '@/components/page'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { storage, store } from '@/lib/utils'

type Section = 'installed' | 'catalog'

/**
 * Hub (Broker accounts): what is installed for this project and this machine, and the shared
 * catalogue to install more from. Publishing stays in the CLI (`graphit hub publish`).
 */
export function HubPage() {
  const { t } = useTranslation()
  const { section } = useParams()
  const tab: Section = section === 'catalog' ? 'catalog' : 'installed'
  return (
    <Page>
      <PageHeader title={t('hub.title')} description={t('hub.description')} />
      <Tabs value={tab}>
        <TabsList aria-label={t('hub.sections')} className="mb-4">
          <TabsTrigger value="installed" asChild>
            <Link to="/hub/installed">{t('hub.installed.tab')}</Link>
          </TabsTrigger>
          <TabsTrigger value="catalog" asChild>
            <Link to="/hub/catalog">{t('hub.catalog.tab')}</Link>
          </TabsTrigger>
        </TabsList>
        <TabsContent value="installed">
          <Installed />
        </TabsContent>
        <TabsContent value="catalog">
          <Catalog />
        </TabsContent>
      </Tabs>
    </Page>
  )
}

function Installed() {
  const { t } = useTranslation()
  const files = useInstalledFiles()
  const libraries = useInstalledLibraries()
  const [removing, setRemoving] = useState<InstalledFile | null>(null)
  const { update, remove } = useHubActions()
  const toast = useToast()
  const name = (entry: { display: { name: string } | null; id: string }) => entry.display?.name ?? entry.id

  return (
    <div className="grid gap-6">
      <section aria-labelledby="hub-files">
        <h2 id="hub-files" className="mb-1 text-md font-semibold">
          {t('hub.installed.files')}
        </h2>
        <p className="mb-3 text-sm text-fg-muted">{t('hub.installed.filesHint')}</p>
        {files.isPending ? (
          <SkeletonList rows={3} label={t('common.loading')} />
        ) : files.isError ? (
          <ErrorState message={errorMessage(files.error, t)} onRetry={() => void files.refetch()} retrying={files.isFetching} />
        ) : files.data.entries.length === 0 ? (
          <Card>
            <EmptyState compact icon={<Boxes />} title={t('hub.installed.noFiles')} action={<Button asChild size="sm"><Link to="/hub/catalog">{t('hub.catalog.browse')}</Link></Button>}>
              {t('hub.installed.noFilesBody')}
            </EmptyState>
          </Card>
        ) : (
          <Card>
            <ul className="divide-y">
              {files.data.entries.map((file) => (
                <li key={`${file.artifact_type}:${file.id}:${JSON.stringify(file.target)}`} className="flex flex-wrap items-center gap-3 px-4 py-3">
                  <span className="min-w-0 flex-1 basis-56">
                    <span className="flex flex-wrap items-center gap-2">
                      <span className="font-medium">{name(file)}</span>
                      <Badge tone="outline">{t(`hub.kind.${file.artifact_type}`, { defaultValue: file.artifact_type })}</Badge>
                      <span className="font-mono text-xs text-fg-muted">{file.version}</span>
                    </span>
                    {file.display?.description && <span className="mt-0.5 block text-sm text-fg-muted">{file.display.description}</span>}
                    {file.target.kind === 'native_binding' && <span className="mt-0.5 block text-xs text-fg-subtle">{t('hub.installed.forAgent', { agent: file.target.binding })}</span>}
                  </span>
                  <span className="flex gap-2">
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={update.isPending}
                      onClick={() =>
                        update.mutate(file, {
                          onSuccess: () => toast({ tone: 'success', title: t('hub.installed.updated'), description: name(file) }),
                          onError: (error) => toast({ tone: 'danger', title: t('hub.installed.updateFailed'), description: errorMessage(error, t) }),
                        })
                      }
                    >
                      <RefreshCw />
                      {t('hub.installed.update')}
                    </Button>
                    <Button size="sm" variant="ghost" className="text-danger hover:bg-danger-soft" onClick={() => setRemoving(file)}>
                      <Trash2 />
                      {t('hub.installed.remove')}
                    </Button>
                  </span>
                </li>
              ))}
            </ul>
          </Card>
        )}
      </section>

      <section aria-labelledby="hub-libraries">
        <h2 id="hub-libraries" className="mb-1 text-md font-semibold">
          {t('hub.installed.libraries')}
        </h2>
        <p className="mb-3 text-sm text-fg-muted">{t('hub.installed.librariesHint')}</p>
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
            <ul className="divide-y">
              {libraries.data.entries.map((library) => (
                <li key={`${library.artifact_type}:${library.id}:${library.version}`} className="px-4 py-3">
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="font-medium">{name(library)}</span>
                    <Badge tone="outline">{t(`hub.kind.${library.artifact_type}`)}</Badge>
                    <span className="font-mono text-xs text-fg-muted">{library.version}</span>
                  </span>
                  {library.display?.description && <span className="mt-0.5 block text-sm text-fg-muted">{library.display.description}</span>}
                </li>
              ))}
            </ul>
          </Card>
        )}
      </section>

      {removing && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setRemoving(null)}
          title={t('hub.installed.removeTitle', { name: name(removing) })}
          impact={t('hub.installed.removeImpact', { agent: removing.target.kind === 'native_binding' ? removing.target.binding : t('hub.installed.allAgents') })}
          confirmLabel={t('hub.installed.remove')}
          pending={remove.isPending}
          onConfirm={() =>
            remove.mutate(removing, {
              onSuccess: () => {
                toast({ tone: 'success', title: t('hub.installed.removed'), description: name(removing) })
                setRemoving(null)
              },
              onError: (error) => toast({ tone: 'danger', title: t('hub.installed.removeFailed'), description: errorMessage(error, t) }),
            })
          }
        />
      )}
    </div>
  )
}

const BINDING_KEY = 'graphit.hub.binding'

function Catalog() {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const [text, setText] = useState('')
  const prefix = useDeferredValue(text)
  const publishers = usePublishers(prefix)
  const producer = params.get('publisher') ?? undefined
  const catalog = useCatalog(producer)
  const [binding, setBinding] = useState<NativeBinding>(() => (storage(BINDING_KEY) as NativeBinding | null) ?? 'claude')
  const { install } = useHubActions()
  const toast = useToast()
  const chosen = publishers.data?.projects.find((p) => p.id === producer)

  const doInstall = (artifact: CatalogArtifact) =>
    install.mutate(
      { producer: producer!, artifact, binding },
      {
        onSuccess: () => toast({ tone: 'success', title: t('hub.catalog.installed'), description: artifact.name }),
        onError: (error) => toast({ tone: 'danger', title: t('hub.catalog.installFailed'), description: errorMessage(error, t) }),
      },
    )

  return (
    <div className="grid gap-4 md:grid-cols-[16rem_minmax(0,1fr)] md:items-start">
      <section aria-labelledby="hub-publishers" className="grid gap-2">
        <h2 id="hub-publishers" className="text-sm font-semibold uppercase tracking-wide text-fg-muted">
          {t('hub.catalog.publishers')}
        </h2>
        <div className="relative">
          <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
          <Input type="search" value={text} onChange={(e) => setText(e.target.value)} placeholder={t('hub.catalog.findPublisher')} aria-label={t('hub.catalog.findPublisher')} className="pl-8" />
        </div>
        {publishers.isPending ? (
          <SkeletonList rows={4} label={t('common.loading')} />
        ) : publishers.isError ? (
          <ErrorState compact message={errorMessage(publishers.error, t)} onRetry={() => void publishers.refetch()} />
        ) : publishers.data.projects.length === 0 ? (
          <p className="text-sm text-fg-muted">{t('hub.catalog.noPublishers')}</p>
        ) : (
          <ul className="grid gap-1" aria-busy={publishers.isFetching}>
            {publishers.data.projects.map((publisher) => (
              <li key={publisher.id}>
                <button
                  type="button"
                  aria-pressed={producer === publisher.id}
                  onClick={() => setParams({ publisher: publisher.id }, { replace: true })}
                  className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left hover:bg-surface-2 aria-pressed:bg-accent-soft aria-pressed:text-accent-soft-fg pointer-coarse:py-2.5"
                >
                  <Users aria-hidden className="size-4 shrink-0 text-fg-subtle" />
                  <span className="truncate">{publisher.name}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section aria-labelledby="hub-artifacts" className="grid min-w-0 gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <h2 id="hub-artifacts" className="min-w-0 flex-1 text-md font-semibold">
            {chosen ? chosen.name : t('hub.catalog.artifacts')}
          </h2>
          <label className="flex items-center gap-2 text-sm text-fg-muted">
            {t('hub.catalog.installFor')}
            <Select
              value={binding}
              onValueChange={(value) => {
                setBinding(value as NativeBinding)
                store(BINDING_KEY, value)
              }}
            >
              <SelectTrigger className="h-8 w-36 pointer-coarse:h-11" aria-label={t('hub.catalog.installFor')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {NATIVE_BINDINGS.map((b) => (
                  <SelectItem key={b} value={b}>
                    {b}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </label>
        </div>
        {!producer ? (
          <Card>
            <EmptyState compact icon={<PackageSearch />} title={t('hub.catalog.pick.title')}>
              {t('hub.catalog.pick.body')}
            </EmptyState>
          </Card>
        ) : catalog.isPending ? (
          <SkeletonList rows={4} label={t('common.loading')} />
        ) : catalog.isError ? (
          <ErrorState message={errorMessage(catalog.error, t)} onRetry={() => void catalog.refetch()} retrying={catalog.isFetching} />
        ) : catalog.data.artifacts.length === 0 ? (
          <Card>
            <EmptyState compact icon={<PackageSearch />} title={t('hub.catalog.empty')} />
          </Card>
        ) : (
          <ul className="grid gap-3 lg:grid-cols-2">
            {catalog.data.artifacts.map((artifact) => {
              const installable = !['ast', 'knowledge'].includes(artifact.artifact_type)
              return (
                <li key={`${artifact.artifact_type}:${artifact.id}`}>
                  <Card className="flex h-full flex-col gap-2 p-4">
                    <span className="flex flex-wrap items-center gap-2">
                      <span className="font-medium">{artifact.name}</span>
                      <Badge tone="outline">{t(`hub.kind.${artifact.artifact_type}`, { defaultValue: artifact.artifact_type })}</Badge>
                      {artifact.latest && <span className="font-mono text-xs text-fg-muted">{artifact.latest}</span>}
                    </span>
                    {artifact.description && <p className="text-sm text-fg-muted">{artifact.description}</p>}
                    {artifact.tags.length > 0 && (
                      <span className="flex flex-wrap gap-1">
                        {artifact.tags.map((tag) => (
                          <Badge key={tag}>#{tag}</Badge>
                        ))}
                      </span>
                    )}
                    <div className="mt-auto pt-1">
                      {installable ? (
                        <Button size="sm" variant="secondary" disabled={install.isPending} onClick={() => doInstall(artifact)}>
                          <Download />
                          {t('hub.catalog.install')}
                        </Button>
                      ) : (
                        <p className="text-xs text-fg-subtle">{t('hub.catalog.cliOnly', { command: `graphit hub install-native` })}</p>
                      )}
                    </div>
                  </Card>
                </li>
              )
            })}
          </ul>
        )}
      </section>
    </div>
  )
}
