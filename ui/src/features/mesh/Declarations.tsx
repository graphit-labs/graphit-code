import { useId, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { FileCode2, Plus, Trash2 } from 'lucide-react'
import { DECLARATION_SIDES, MESH_KINDS, useMeshDeclarations, type DeclarationSide, type MeshDeclared, type MeshDeleteInput, type MeshKind, type MeshWriteSelection } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Dialog, DialogBody, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Field } from '@/components/ui/label'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { DECLARATIONS_FILE, IDENTITY_EXAMPLES, sideHasKind, useDeclare } from './declare'
import { KindSwatch } from './parts'

export type ProjectOption = { id: string; name: string }

/** One entry to delete, with what the confirmation says about it. */
type Pending = { input: MeshDeleteInput; label: string }

/**
 * What a project's `.graphit/mesh.yaml` declares at this version: aliases, provided and
 * consumed entries, and ignore rules. Each can be deleted, and new ones added. Local scope only.
 */
export function Declarations({ selection, systemName, projects }: { selection: MeshWriteSelection; systemName: string; projects: ProjectOption[] }) {
  const { t } = useTranslation()
  const declarations = useMeshDeclarations(selection.project, selection.version)
  const declare = useDeclare()
  const [adding, setAdding] = useState(false)
  const [pending, setPending] = useState<Pending | null>(null)
  const file = declarations.data?.file ?? DECLARATIONS_FILE
  const d = declarations.data?.declarations
  const total = d ? d.aliases.length + d.provides.length + d.consumes.length + d.ignore.length : 0

  return (
    <section aria-labelledby="mesh-declarations-title" className="mt-4 border-t pt-4">
      <div className="mb-2 flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <h3 id="mesh-declarations-title" className="text-xs font-semibold uppercase tracking-wide text-fg-muted">
            {t('mesh.declarations.title')} <span className="tabular font-normal text-fg-subtle">{total}</span>
          </h3>
          <p className="mt-0.5 flex items-center gap-1 text-xs text-fg-subtle">
            <FileCode2 aria-hidden className="size-3" />
            <code className="font-mono">{file}</code>
          </p>
        </div>
        <Button variant="secondary" size="sm" onClick={() => setAdding(true)}>
          <Plus />
          {t('mesh.declarations.add')}
        </Button>
      </div>
      <p className="mb-3 text-xs text-fg-muted">{t('mesh.declarations.help')}</p>

      {declarations.isPending ? (
        <SkeletonList rows={3} label={t('common.loading')} />
      ) : declarations.isError ? (
        <ErrorState compact message={errorMessage(declarations.error, t)} onRetry={() => void declarations.refetch()} retrying={declarations.isFetching} />
      ) : total === 0 ? (
        <p className="text-sm text-fg-muted">{t('mesh.declarations.none')}</p>
      ) : (
        <div className="grid gap-3">
          {d!.aliases.length > 0 && (
            <Group title={t('mesh.declarations.groups.alias')}>
              {d!.aliases.map((alias) => (
                <Row key={alias} label={alias} onDelete={() => setPending({ input: { side: 'alias', identity: alias }, label: alias })}>
                  <span className="break-all font-mono text-sm">{alias}</span>
                </Row>
              ))}
            </Group>
          )}
          {(['provides', 'consumes'] as const).map(
            (side) =>
              d![side].length > 0 && (
                <Group key={side} title={t(`mesh.declarations.groups.${side}`)}>
                  {d![side].map((entry) => (
                    <Row
                      key={`${entry.kind}:${entry.identity}:${entry.target?.project ?? ''}`}
                      label={entry.identity}
                      onDelete={() => setPending({ input: { side, kind: entry.kind, identity: entry.identity, ...(entry.target ? { target: entry.target.project } : {}) }, label: entry.identity })}
                    >
                      <DeclaredEntry entry={entry} />
                    </Row>
                  ))}
                </Group>
              ),
          )}
          {d!.ignore.length > 0 && (
            <Group title={t('mesh.declarations.groups.ignore')}>
              {d!.ignore.map((entry) => (
                <Row key={`${entry.kind}:${entry.identity}`} label={entry.identity} onDelete={() => setPending({ input: { side: 'ignore', kind: entry.kind, identity: entry.identity }, label: entry.identity })}>
                  <span className="flex min-w-0 items-center gap-1.5">
                    <KindSwatch kind={entry.kind} className="size-2" />
                    <span className="break-all font-mono text-sm">{entry.identity}</span>
                  </span>
                </Row>
              ))}
            </Group>
          )}
        </div>
      )}

      <DeclarationDialog open={adding} onOpenChange={setAdding} selection={selection} systemName={systemName} projects={projects} />
      <ConfirmDialog
        open={!!pending}
        onOpenChange={(open) => !open && setPending(null)}
        title={t('mesh.declarations.deleteTitle')}
        impact={t('mesh.declarations.deleteImpact', { identity: pending?.label ?? '', file, system: systemName })}
        confirmLabel={t('common.delete')}
        pending={declare.pending}
        onConfirm={() => {
          if (!pending) return
          void declare.remove(selection, pending.input).then(() => setPending(null))
        }}
      />
    </section>
  )
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div>
      <h4 className="mb-1 text-xs font-medium text-fg-muted">{title}</h4>
      <ul aria-label={title} className="divide-y rounded-md border">
        {children}
      </ul>
    </div>
  )
}

function Row({ label, onDelete, children }: { label: string; onDelete: () => void; children: ReactNode }) {
  const { t } = useTranslation()
  return (
    <li className="flex items-start gap-2 px-3 py-2">
      <div className="min-w-0 flex-1">{children}</div>
      <Button variant="danger-ghost" size="icon-sm" aria-label={t('mesh.declarations.delete', { identity: label })} onClick={onDelete}>
        <Trash2 />
      </Button>
    </li>
  )
}

function DeclaredEntry({ entry }: { entry: MeshDeclared }) {
  const { t } = useTranslation()
  return (
    <>
      <span className="flex min-w-0 items-center gap-1.5">
        <KindSwatch kind={entry.kind} className="size-2" />
        <span className="break-all font-mono text-sm">{entry.identity}</span>
      </span>
      <span className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-fg-muted">
        <Badge tone="outline">{t(`mesh.kinds.${entry.kind}`)}</Badge>
        <Badge tone="accent">{t(`mesh.origins.${entry.origin}`)}</Badge>
        {entry.version && <Badge className="font-mono">{entry.version}</Badge>}
        {entry.target && (
          <span>
            {t('mesh.edge.to')} <span className="font-medium text-fg">{entry.target.version ? `${entry.target.project}@${entry.target.version}` : entry.target.project}</span>
          </span>
        )}
      </span>
      {entry.note && <span className="mt-1 block text-xs text-fg-muted">{entry.note}</span>}
    </>
  )
}

export type DeclarationDraft = { side: DeclarationSide; kind: MeshKind; identity: string; target: string; note: string }

const EMPTY: DeclarationDraft = { side: 'consumes', kind: 'http', identity: '', target: '', note: '' }

/**
 * Adds an entry to a project's `.graphit/mesh.yaml`: an alias, something it provides or
 * consumes (with an optional provider), or an ignore rule. `initial` pre-fills the form.
 */
export function DeclarationDialog({
  open,
  onOpenChange,
  selection,
  systemName,
  projects,
  initial,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  selection: MeshWriteSelection
  systemName: string
  projects: ProjectOption[]
  initial?: Partial<DeclarationDraft>
}) {
  const { t } = useTranslation()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('mesh.declarations.addTitle')}</DialogTitle>
          <DialogDescription>{t('mesh.declarations.addBody', { system: systemName, file: DECLARATIONS_FILE })}</DialogDescription>
        </DialogHeader>
        {/* Mounted only while open, so every opening starts from `initial`. */}
        {open && <DeclarationForm selection={selection} projects={projects} initial={initial} onDone={() => onOpenChange(false)} />}
      </DialogContent>
    </Dialog>
  )
}

function DeclarationForm({ selection, projects, initial, onDone }: { selection: MeshWriteSelection; projects: ProjectOption[]; initial?: Partial<DeclarationDraft>; onDone: () => void }) {
  const { t } = useTranslation()
  const id = useId()
  const declare = useDeclare()
  const [draft, setDraft] = useState<DeclarationDraft>({ ...EMPTY, ...initial })
  const [error, setError] = useState<string | null>(null)
  const set = (changes: Partial<DeclarationDraft>) => {
    setDraft((current) => ({ ...current, ...changes }))
    setError(null)
  }
  const kinded = sideHasKind(draft.side)
  const described = draft.side === 'provides' || draft.side === 'consumes'

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const identity = draft.identity.trim()
    if (!identity) {
      setError(t('mesh.declarations.identityRequired'))
      return
    }
    const target = draft.target.trim()
    const note = draft.note.trim()
    void declare
      .save(
        selection,
        {
          side: draft.side,
          identity,
          ...(kinded ? { kind: draft.kind } : {}),
          ...(draft.side === 'consumes' && target ? { target } : {}),
          ...(described && note ? { note } : {}),
        },
        true,
      )
      .then((failure) => (failure ? setError(failure) : onDone()))
  }

  return (
    <form onSubmit={submit} noValidate className="contents">
      <DialogBody className="grid gap-4">
        <div className="grid gap-1.5">
          <span id={`${id}-side`} className="text-sm font-medium">
            {t('mesh.declarations.side')}
          </span>
          <Segmented aria-labelledby={`${id}-side`} value={draft.side} onValueChange={(v) => set({ side: v as DeclarationSide })} className="w-fit">
            {DECLARATION_SIDES.map((side) => (
              <SegmentedItem key={side} value={side}>
                {t(`mesh.declarations.sides.${side}`)}
              </SegmentedItem>
            ))}
          </Segmented>
          <p className="text-sm text-fg-muted">{t(`mesh.declarations.sideHelp.${draft.side}`)}</p>
        </div>
        {kinded && (
          <Field id={`${id}-kind`} label={t('mesh.declarations.kind')}>
            <Select value={draft.kind} onValueChange={(v) => set({ kind: v as MeshKind })}>
              <SelectTrigger id={`${id}-kind`} aria-label={t('mesh.declarations.kind')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {MESH_KINDS.map((kind) => (
                  <SelectItem key={kind} value={kind}>
                    {t(`mesh.kinds.${kind}`)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Field>
        )}
        <Field id={`${id}-identity`} label={t(draft.side === 'alias' ? 'mesh.declarations.alias' : 'mesh.declarations.identity')} hint={t('mesh.declarations.example', { example: IDENTITY_EXAMPLES[kinded ? draft.kind : 'alias'] })}>
          <Input
            id={`${id}-identity`}
            value={draft.identity}
            autoComplete="off"
            spellCheck={false}
            className="font-mono"
            placeholder={IDENTITY_EXAMPLES[kinded ? draft.kind : 'alias']}
            aria-describedby={`${id}-identity-hint`}
            onChange={(e) => set({ identity: e.target.value })}
          />
        </Field>
        {draft.side === 'consumes' && (
          <Field id={`${id}-target`} label={t('mesh.declarations.target')} hint={t('mesh.declarations.targetHint')}>
            <Input id={`${id}-target`} list={`${id}-projects`} value={draft.target} autoComplete="off" aria-describedby={`${id}-target-hint`} onChange={(e) => set({ target: e.target.value })} />
            <datalist id={`${id}-projects`}>
              {projects.map((project) => (
                <option key={project.id} value={project.name} />
              ))}
            </datalist>
          </Field>
        )}
        {described && (
          <Field id={`${id}-note`} label={t('mesh.declarations.note')}>
            <Input id={`${id}-note`} value={draft.note} placeholder={t('mesh.declarations.notePlaceholder')} onChange={(e) => set({ note: e.target.value })} />
          </Field>
        )}
        {error && (
          <p role="alert" className="rounded-md bg-danger-soft px-3 py-2 text-sm text-danger">
            {error}
          </p>
        )}
      </DialogBody>
      <DialogFooter>
        <Button variant="secondary" onClick={onDone}>
          {t('common.cancel')}
        </Button>
        <Button variant="primary" type="submit" disabled={declare.pending}>
          {t('common.save')}
        </Button>
      </DialogFooter>
    </form>
  )
}
