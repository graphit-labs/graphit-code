import { useId, useRef, useState, type FormEvent, type ReactNode } from 'react'
import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, Download, FolderOpen, PackagePlus, Send, Upload } from 'lucide-react'
import {
  FILE_KINDS,
  isContext,
  listingKey,
  useAuthored,
  useAuthoredContent,
  useAuthoredReview,
  useCatalogue,
  useHubProvider,
  useInstallLocal,
  useProjectScope,
  usePublish,
  type ArtifactKind,
  type AuthoredResource,
  type Listing,
  type ProjectHook,
  type PublicationDraft,
} from '@/api/hub'
import { useProject } from '@/app/project'
import { SectionTitle } from '@/components/page'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Button, buttonVariants } from '@/components/ui/button'
import { Card } from '@/components/ui/card'
import { Dialog, DialogBody, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input, Textarea } from '@/components/ui/input'
import { Field, Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { Switch } from '@/components/ui/switch'
import { useToast } from '@/components/ui/toast'
import { errorMessage } from '@/lib/errors'
import { cn } from '@/lib/utils'
import { Branches } from './Branches'
import { FileView } from './FileView'
import { BindingSelect, KindBadge, KindIcon } from './kinds'
import { groupBranches, hookName, isBranch, publishError, useBinding } from './lib'

/**
 * Share: what this project publishes on the Broker, the resources it maintains that can be
 * published or installed for an agent, and a guided upload of a ready package.
 */
export function Share() {
  const { t } = useTranslation()
  const scope = useProjectScope()
  if (!scope) {
    return (
      <Card>
        <ProjectGate>
          <EmptyState icon={<Send />} title={t('hub.share.noProject.title')}>
            {t('hub.share.noProject.body')}
          </EmptyState>
        </ProjectGate>
      </Card>
    )
  }
  return (
    <div className="grid gap-8">
      <Published />
      <Authored />
      <UploadPackage />
    </div>
  )
}

function Published() {
  const { t } = useTranslation()
  const scope = useProjectScope()
  const project = useProject()
  const catalogue = useCatalogue()
  const mine = catalogue.listings.filter((l) => l.producer === scope?.project_id)
  // Branches indexed from the repository are listed by branch, below the other artifacts.
  const own = mine.filter((l) => !isBranch(l))
  const branches = groupBranches(mine)
  return (
    <>
      <section aria-labelledby="hub-published" className="grid gap-3">
        <div>
          <SectionTitle id="hub-published" count={catalogue.pending ? null : own.length}>
            {t('hub.share.published', { project: project?.name ?? '' })}
          </SectionTitle>
          <p className="text-sm text-fg-muted">{t('hub.share.publishedHint')}</p>
        </div>
        {catalogue.pending && own.length === 0 ? (
          <SkeletonList rows={2} label={t('common.loading')} />
        ) : catalogue.publishers.isError ? (
          <ErrorState message={errorMessage(catalogue.publishers.error, t)} onRetry={() => void catalogue.refetch()} retrying={catalogue.fetching} />
        ) : own.length === 0 ? (
          branches.length === 0 && (
            <Card>
              <EmptyState compact icon={<Send />} title={t('hub.share.nothingPublished')} />
            </Card>
          )
        ) : (
          <Card>
            <ul className="divide-y" aria-label={t('hub.share.publishedList')}>
              {own.map((listing) => (
                <li key={listingKey(listing)}>
                  <Link
                    to={`/hub/catalog?item=${encodeURIComponent(listingKey(listing))}`}
                    className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3 hover:bg-surface-2"
                  >
                    <KindIcon kind={listing.artifact_type} className="size-4 shrink-0 text-fg-subtle" />
                    <span className="min-w-0 flex-1 basis-36 truncate font-medium">{listing.name}</span>
                    <KindBadge kind={listing.artifact_type} />
                    <span className="text-sm text-fg-muted">
                      {listing.latest ? t('hub.share.latest', { version: listing.latest }) : t('hub.share.noLatest')} ·{' '}
                      {t('hub.detail.versions', { count: listing.versions.length })}
                    </span>
                  </Link>
                </li>
              ))}
            </ul>
          </Card>
        )}
      </section>
      <Branches branches={branches} own />
    </>
  )
}

function Authored() {
  const { t } = useTranslation()
  const authored = useAuthored()
  const [open, setOpen] = useState<AuthoredResource | null>(null)
  const [publishing, setPublishing] = useState<AuthoredResource | null>(null)
  const [publishingHook, setPublishingHook] = useState<ProjectHook | null>(null)
  const key = (r: AuthoredResource) => `${r.artifact_type}/${r.id}/${r.version}`
  return (
    <section aria-labelledby="hub-authored" className="grid gap-3">
      <div>
        <SectionTitle id="hub-authored">{t('hub.share.authored')}</SectionTitle>
        <p className="text-sm text-fg-muted">{t('hub.share.authoredHint')}</p>
      </div>
      {authored.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} />
      ) : authored.isError ? (
        <ErrorState message={errorMessage(authored.error, t)} onRetry={() => void authored.refetch()} retrying={authored.isFetching} />
      ) : authored.data.entries.length === 0 && authored.data.project_hooks.length === 0 ? (
        <Card>
          <EmptyState compact icon={<FolderOpen />} title={t('hub.share.noAuthored')}>
            {t('hub.share.noAuthoredBody')}
          </EmptyState>
        </Card>
      ) : (
        <Card>
          <ul className="divide-y" aria-label={t('hub.share.authored')}>
            {authored.data.entries.map((resource) => {
              const expanded = open && key(open) === key(resource)
              return (
                <li key={key(resource)} className="grid gap-3 px-4 py-3">
                  <div className="flex flex-wrap items-center gap-3">
                    <KindIcon kind={resource.artifact_type} className="size-4 shrink-0 text-fg-subtle" />
                    <span className="flex min-w-0 flex-1 basis-48 flex-wrap items-center gap-2">
                      <span className="truncate font-medium">{resource.id}</span>
                      <KindBadge kind={resource.artifact_type} />
                      <span className="font-mono text-xs text-fg-muted">{resource.version}</span>
                    </span>
                    <span className="flex flex-wrap gap-1">
                      <Button size="sm" variant="ghost" aria-expanded={!!expanded} onClick={() => setOpen(expanded ? null : resource)}>
                        <FolderOpen />
                        {expanded ? t('hub.installed.hideFiles') : t('hub.installed.showFiles')}
                      </Button>
                      {!isContext(resource.artifact_type) && (
                        <Button size="sm" variant="secondary" onClick={() => setPublishing(resource)}>
                          <Send />
                          {t('hub.share.publish')}
                        </Button>
                      )}
                    </span>
                  </div>
                  {expanded && <AuthoredFiles resource={resource} />}
                </li>
              )
            })}
            {authored.data.project_hooks.map((hook) => (
              <li key={`hook-file/${hook.file}`} className="flex flex-wrap items-center gap-3 px-4 py-3">
                <KindIcon kind="hook" className="size-4 shrink-0 text-fg-subtle" />
                <span className="flex min-w-0 flex-1 basis-48 flex-wrap items-center gap-2">
                  <span className="truncate font-mono text-sm font-medium">{hook.file}</span>
                  <KindBadge kind="hook" />
                  <span className="text-xs text-fg-muted">{hook.runner === 'agent' ? t('hub.share.hookAgent', { event: hook.event }) : t('hub.share.hookShell', { event: hook.event })}</span>
                </span>
                <Button size="sm" variant="secondary" onClick={() => setPublishingHook(hook)}>
                  <Send />
                  {t('hub.share.publish')}
                </Button>
              </li>
            ))}
          </ul>
        </Card>
      )}
      {publishing && <PublishDialog resource={publishing} onClose={() => setPublishing(null)} />}
      {publishingHook && <PublishDialog resource={{ artifact_type: 'hook', id: publishingHook.file, version: '' }} hookFile={publishingHook.file} onClose={() => setPublishingHook(null)} />}
    </section>
  )
}

function AuthoredFiles({ resource }: { resource: AuthoredResource }) {
  const { t } = useTranslation()
  const review = useAuthoredReview(resource)
  const files = (review.data?.entries ?? []).filter((e) => e.kind === 'File').map((e) => e.path)
  const [path, setPath] = useState<string | undefined>()
  const chosen = path ?? files[0]
  const content = useAuthoredContent(resource, chosen)
  const install = useInstallLocal()
  const [binding, setBinding] = useBinding()
  const toast = useToast()
  const installable = ['agent', 'skill', 'command', 'workflow'].includes(resource.artifact_type)
  return (
    <div className="grid min-w-0 gap-3 rounded-lg bg-surface-2/50 p-3">
      {review.isPending ? (
        <SkeletonList rows={2} label={t('common.loading')} />
      ) : review.isError ? (
        <ErrorState compact message={errorMessage(review.error, t)} onRetry={() => void review.refetch()} retrying={review.isFetching} />
      ) : files.length === 0 ? (
        <p className="text-sm text-fg-muted">{t('hub.share.noFiles')}</p>
      ) : (
        <FileView path={chosen ?? ''} onPath={setPath} read={content} paths={files} />
      )}
      {installable && (
        <div className="flex flex-wrap items-center gap-2 border-t pt-3">
          <Label className="text-sm text-fg-muted">{t('hub.share.installLocal')}</Label>
          <BindingSelect value={binding} onChange={setBinding} />
          <Button
            size="sm"
            variant="secondary"
            disabled={install.isPending}
            onClick={() =>
              install.mutate(
                { resource, binding },
                {
                  onSuccess: () => toast({ tone: 'success', title: t('hub.install.done'), description: t('hub.install.doneBody', { name: resource.id, agent: t(`hub.bindings.${binding}`, { defaultValue: binding }) }) }),
                  onError: (error) => toast({ tone: 'danger', title: t('hub.install.failed'), description: errorMessage(error, t) }),
                },
              )
            }
          >
            <Download />
            {t('hub.share.installLocalAction')}
          </Button>
        </div>
      )}
    </div>
  )
}

/** A new version starts from what the catalogue already says about the artifact, if anything. */
const emptyDraft = (resource?: AuthoredResource, published?: Listing): PublicationDraft => ({
  artifact_type: (resource?.artifact_type as ArtifactKind | undefined) ?? 'skill',
  id: resource?.id ?? '',
  version: resource?.version ?? '',
  name: published?.name ?? '',
  description: published?.description ?? '',
  author: published?.author ?? '',
  tags: published?.tags ?? [],
  set_latest: true,
})

type Errors = Partial<Record<'id' | 'version' | 'name' | 'file', string>>

function useValidate() {
  const { t } = useTranslation()
  return (draft: PublicationDraft): Errors => {
    const errors: Errors = {}
    if (!draft.id.trim()) errors.id = t('hub.share.form.required')
    else if (draft.artifact_type === 'hook' && !hookName(draft.id.trim())) errors.id = t('hub.share.form.hookId')
    if (!draft.version.trim()) errors.version = t('hub.share.form.required')
    else if (draft.version.trim().toLowerCase() === 'latest') errors.version = t('hub.share.form.notLatest')
    if (!draft.name.trim()) errors.name = t('hub.share.form.required')
    return errors
  }
}

/** The description of a publication: what people see in the catalogue. */
function PublicationFields({ draft, onChange, errors, lockIdentity = false }: { draft: PublicationDraft; onChange: (draft: PublicationDraft) => void; errors: Errors; lockIdentity?: boolean }) {
  const { t } = useTranslation()
  const base = useId()
  // The typed text is kept as is, so a trailing comma can start the next tag.
  const [tags, setTags] = useState(() => draft.tags.join(', '))
  const set = <K extends keyof PublicationDraft>(key: K, value: PublicationDraft[K]) => onChange({ ...draft, [key]: value })
  return (
    <div className="grid gap-3">
      <div className="grid gap-3 sm:grid-cols-2">
        <Field id={`${base}-id`} label={t('hub.share.form.id')} hint={t('hub.share.form.idHint')} error={errors.id}>
          <Input id={`${base}-id`} value={draft.id} readOnly={lockIdentity} onChange={(e) => set('id', e.target.value)} className="font-mono" aria-invalid={!!errors.id} required />
        </Field>
        <Field id={`${base}-version`} label={t('hub.share.form.version')} hint={lockIdentity ? t('hub.share.form.versionLocked') : t('hub.share.form.versionHint')} error={errors.version}>
          <Input id={`${base}-version`} value={draft.version} readOnly={lockIdentity} onChange={(e) => set('version', e.target.value)} className="font-mono" aria-invalid={!!errors.version} required />
        </Field>
      </div>
      <Field id={`${base}-name`} label={t('hub.share.form.name')} error={errors.name}>
        <Input id={`${base}-name`} value={draft.name} onChange={(e) => set('name', e.target.value)} aria-invalid={!!errors.name} required />
      </Field>
      <Field id={`${base}-description`} label={t('hub.share.form.description')} hint={t('hub.share.form.descriptionHint')}>
        <Textarea id={`${base}-description`} value={draft.description} onChange={(e) => set('description', e.target.value)} rows={3} />
      </Field>
      <div className="grid gap-3 sm:grid-cols-2">
        <Field id={`${base}-tags`} label={t('hub.share.form.tags')} hint={t('hub.share.form.tagsHint')}>
          <Input
            id={`${base}-tags`}
            value={tags}
            onChange={(e) => {
              setTags(e.target.value)
              set(
                'tags',
                e.target.value
                  .split(',')
                  .map((tag) => tag.trim())
                  .filter(Boolean),
              )
            }}
          />
        </Field>
        <Field id={`${base}-author`} label={t('hub.share.form.author')}>
          <Input id={`${base}-author`} value={draft.author} onChange={(e) => set('author', e.target.value)} />
        </Field>
      </div>
      {!isContext(draft.artifact_type) && (
        <div className="flex items-center gap-2">
          <Switch id={`${base}-latest`} checked={draft.set_latest} onCheckedChange={(value) => set('set_latest', value)} />
          <Label htmlFor={`${base}-latest`}>{t('hub.share.form.setLatest')}</Label>
        </div>
      )}
    </div>
  )
}

function PublishedNotice({ producer, kind, id, version, children }: { producer: string; kind: string; id: string; version: string; children?: ReactNode }) {
  const { t } = useTranslation()
  return (
    <div role="status" className="flex flex-wrap items-start gap-3 rounded-lg border border-success/30 bg-success-soft p-4">
      <CheckCircle2 aria-hidden className="mt-0.5 size-4 shrink-0 text-success" />
      <div className="min-w-[12rem] flex-1">
        <p className="font-medium">{t('hub.share.done', { id, version })}</p>
        <p className="text-sm text-fg-muted">{t('hub.share.doneBody')}</p>
      </div>
      <Button asChild size="sm" variant="secondary">
        <Link to={`/hub/catalog?item=${encodeURIComponent(`${producer}/${kind}/${id}`)}`}>{t('hub.share.findIt')}</Link>
      </Button>
      {children}
    </div>
  )
}

/**
 * Publish a version of a resource. A hook file written in `.graphit/hooks` (`hookFile`) has no
 * version yet and may take an id with a prefix, as long as it ends in the file's name.
 */
function PublishDialog({ resource, hookFile, onClose }: { resource: AuthoredResource; hookFile?: string; onClose: () => void }) {
  const { t } = useTranslation()
  const provider = useHubProvider()
  const scope = useProjectScope()
  const catalogue = useCatalogue()
  const published = catalogue.listings.find((l) => l.producer === scope?.project_id && l.artifact_type === resource.artifact_type && l.id === resource.id)
  const [draft, setDraft] = useState(() => emptyDraft(resource, published))
  const [errors, setErrors] = useState<Errors>({})
  const validate = useValidate()
  const { files } = usePublish()
  const toast = useToast()
  const submit = (event: FormEvent) => {
    event.preventDefault()
    const found = validate(draft)
    if (hookFile && !found.id && draft.id.trim().split('/').pop() !== hookFile) found.id = t('hub.share.form.hookFile', { file: hookFile })
    setErrors(found)
    if (Object.keys(found).length) return
    files.mutate(draft, {
      onSuccess: () => {
        toast({ tone: 'success', title: t('hub.share.done', { id: draft.id, version: draft.version }), description: t('hub.share.doneBody') })
        onClose()
      },
    })
  }
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-xl">
        <form onSubmit={submit} className="contents" noValidate>
          <DialogHeader>
            <DialogTitle>{t('hub.share.publishTitle', { id: resource.id })}</DialogTitle>
            <DialogDescription>{t('hub.share.publishBody', { provider: provider ?? '' })}</DialogDescription>
          </DialogHeader>
          <DialogBody className="grid gap-4">
            <PublicationFields draft={draft} onChange={setDraft} errors={errors} lockIdentity={!hookFile} />
            {files.isError && <ErrorState compact title={t('hub.share.failed')} message={publishError(files.error, t)} />}
          </DialogBody>
          <DialogFooter>
            <Button type="button" variant="secondary" onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button type="submit" variant="primary" disabled={files.isPending}>
              <Send />
              {files.isPending ? t('hub.share.publishing') : t('hub.share.publish')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

const STEPS = ['package', 'describe', 'review'] as const
type Step = (typeof STEPS)[number]

/** Guided upload: choose the kind and the package, describe it, review, publish. */
function UploadPackage() {
  const { t } = useTranslation()
  const scope = useProjectScope()
  const project = useProject()
  const provider = useHubProvider()
  const [step, setStep] = useState<Step>('package')
  const [draft, setDraft] = useState(() => emptyDraft())
  const [file, setFile] = useState<File | null>(null)
  const [errors, setErrors] = useState<Errors>({})
  const validate = useValidate()
  const { upload } = usePublish()
  const input = useRef<HTMLInputElement>(null)
  const fileId = useId()
  const kindId = useId()
  const extension = isContext(draft.artifact_type) ? `.${draft.artifact_type}` : '.zip'

  const next = (event: FormEvent) => {
    event.preventDefault()
    if (step === 'package') {
      if (!file || !file.name.toLowerCase().endsWith(extension)) {
        setErrors({ file: t('hub.share.upload.fileError', { extension }) })
        return
      }
      setErrors({})
      setStep('describe')
    } else if (step === 'describe') {
      const found = validate(draft)
      setErrors(found)
      if (!Object.keys(found).length) setStep('review')
    } else if (file) {
      upload.mutate({ draft, file })
    }
  }
  const restart = () => {
    upload.reset()
    setDraft(emptyDraft())
    setFile(null)
    setStep('package')
    if (input.current) input.current.value = ''
  }
  const index = STEPS.indexOf(step)

  return (
    <section aria-labelledby="hub-upload" className="grid gap-3">
      <div>
        <SectionTitle id="hub-upload">{t('hub.share.upload.title')}</SectionTitle>
        <p className="text-sm text-fg-muted">{t('hub.share.upload.hint')}</p>
      </div>
      <Card className="grid gap-4 p-4">
        <ol className="flex flex-wrap gap-x-4 gap-y-1 text-sm" aria-label={t('hub.share.upload.steps')}>
          {STEPS.map((s, i) => (
            <li key={s} aria-current={s === step ? 'step' : undefined} className={cn('flex items-center gap-1.5', i <= index ? 'text-fg' : 'text-fg-subtle')}>
              <span className={cn('flex size-5 items-center justify-center rounded-full text-xs', i <= index ? 'bg-accent text-accent-fg' : 'bg-surface-2')}>{i + 1}</span>
              {t(`hub.share.upload.step.${s}`)}
            </li>
          ))}
        </ol>
        {upload.isSuccess ? (
          <PublishedNotice producer={scope?.project_id ?? ''} kind={draft.artifact_type} id={draft.id.trim()} version={draft.version.trim()}>
            <Button size="sm" variant="ghost" onClick={restart}>
              {t('hub.share.upload.another')}
            </Button>
          </PublishedNotice>
        ) : (
          <form onSubmit={next} className="grid gap-4" noValidate>
            {step === 'package' && (
              <div className="grid gap-3 sm:grid-cols-2">
                <div className="grid gap-1.5">
                  <Label htmlFor={kindId}>{t('hub.share.upload.kind')}</Label>
                  <Select
                    value={draft.artifact_type}
                    onValueChange={(value) => {
                      setDraft({ ...draft, artifact_type: value as ArtifactKind })
                      setFile(null)
                      if (input.current) input.current.value = ''
                    }}
                  >
                    <SelectTrigger id={kindId}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {[...FILE_KINDS, 'ast', 'knowledge'].map((k) => (
                        <SelectItem key={k} value={k}>
                          {t(`hub.kind.${k}`)}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                <Field id={fileId} label={t('hub.share.upload.file')} hint={t('hub.share.upload.fileHint', { extension })} error={errors.file}>
                  <div className="flex min-w-0 items-center gap-2">
                    <input
                      ref={input}
                      id={fileId}
                      type="file"
                      accept={extension}
                      className="peer sr-only"
                      onChange={(e) => {
                        setFile(e.target.files?.[0] ?? null)
                        setErrors({})
                      }}
                      aria-invalid={!!errors.file}
                    />
                    <label
                      htmlFor={fileId}
                      className={cn(buttonVariants({ variant: 'secondary', size: 'sm' }), 'shrink-0 cursor-pointer peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-ring')}
                    >
                      <FolderOpen />
                      {t('hub.share.upload.choose')}
                    </label>
                    <span className="min-w-0 text-sm text-fg-muted [overflow-wrap:anywhere]">{file ? t('hub.share.upload.chosen', { name: file.name, size: Math.ceil(file.size / 1024) }) : t('hub.share.upload.noFile')}</span>
                  </div>
                </Field>
                <p className="text-sm text-fg-muted sm:col-span-2">{isContext(draft.artifact_type)
                    ? t('hub.share.upload.nativeHint')
                    : draft.artifact_type === 'hook'
                    ? t('hub.share.upload.hookHint')
                    : draft.artifact_type === 'power'
                    ? t('hub.share.upload.powerHint')
                    : t('hub.share.upload.zipHint')}</p>
              </div>
            )}
            {step === 'describe' && <PublicationFields draft={draft} onChange={setDraft} errors={errors} />}
            {step === 'review' && (
              <dl className="grid gap-x-4 gap-y-2 text-sm sm:grid-cols-[10rem_minmax(0,1fr)]">
                {(
                  [
                    [t('hub.share.review.package'), file?.name ?? ''],
                    [t('hub.share.review.artifact'), `${t(`hub.kind.${draft.artifact_type}`)} · ${draft.id}`],
                    [t('hub.share.review.version'), draft.version],
                    [t('hub.share.review.name'), draft.name],
                    [t('hub.share.review.tags'), draft.tags.join(', ') || '—'],
                    [t('hub.share.review.publisher'), t('hub.share.review.publisherOn', { project: project?.name ?? scope?.project_id ?? '', provider: provider ?? '' })],
                    ...(isContext(draft.artifact_type) ? [] : [[t('hub.share.review.latest'), draft.set_latest ? t('hub.share.review.latestYes') : t('hub.share.review.latestNo')]]),
                  ] as Array<[string, string]>
                ).map(([label, value]) => (
                  <div key={label} className="contents">
                    <dt className="text-fg-muted">{label}</dt>
                    <dd className="min-w-0 break-words font-medium">{value}</dd>
                  </div>
                ))}
              </dl>
            )}
            {upload.isError && <ErrorState compact title={t('hub.share.failed')} message={publishError(upload.error, t)} />}
            <div className="flex flex-wrap justify-end gap-2">
              {index > 0 && (
                <Button type="button" variant="secondary" disabled={upload.isPending} onClick={() => setStep(STEPS[index - 1]!)}>
                  {t('hub.share.upload.back')}
                </Button>
              )}
              <Button type="submit" variant="primary" disabled={upload.isPending}>
                {step === 'review' ? <Upload /> : <PackagePlus />}
                {step === 'package' ? t('hub.share.upload.toDescribe') : step === 'describe' ? t('hub.share.upload.toReview') : upload.isPending ? t('hub.share.publishing') : t('hub.share.upload.publish')}
              </Button>
            </div>
          </form>
        )}
      </Card>
    </section>
  )
}
