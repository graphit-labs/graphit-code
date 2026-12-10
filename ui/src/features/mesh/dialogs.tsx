import { useId, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { externalSlug, MESH_FILE, MESH_KINDS, type MeshEdge, type MeshKind, type MeshKnown, type MeshSaveInput, type MeshWriteSelection } from '@/api/mesh'
import { Button } from '@/components/ui/button'
import { Dialog, DialogBody, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Field } from '@/components/ui/label'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { ConflictNotice } from './Conflict'
import { choiceOf, IDENTITY_EXAMPLES, onServer, parseEvidence, targetInput, useMeshEdit, type Conflict, type Outcome, type TargetChoice } from './editing'
import { TargetPicker } from './TargetPicker'

/** A refused write, kept with the text it used so its conflict can be looked up and retried. */
type Refusal = { message: string; conflict?: Conflict; query: string }

function Failure({ refusal, onChoose, onDistinct, pending }: { refusal: Refusal | null; onChoose?: (system: MeshKnown) => void; onDistinct?: (ids: string[]) => void; pending: boolean }) {
  if (!refusal) return null
  if (refusal.conflict) return <ConflictNotice conflict={refusal.conflict} query={refusal.query} onChoose={onChoose} onDistinct={onDistinct} pending={pending} />
  return (
    <p role="alert" className="rounded-md bg-danger-soft px-3 py-2 text-sm text-danger">
      {refusal.message}
    </p>
  )
}

function Shell({ open, onOpenChange, title, description, children }: { open: boolean; onOpenChange: (open: boolean) => void; title: string; description: ReactNode; children: ReactNode }) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        {/* Mounted only while open, so every opening starts afresh. */}
        {open && children}
      </DialogContent>
    </Dialog>
  )
}

function Actions({ onCancel, pending }: { onCancel: () => void; pending: boolean }) {
  const { t } = useTranslation()
  return (
    <DialogFooter>
      <Button variant="secondary" onClick={onCancel}>
        {t('common.cancel')}
      </Button>
      <Button variant="primary" type="submit" disabled={pending}>
        {t('common.save')}
      </Button>
    </DialogFooter>
  )
}

const RELATION_KINDS = MESH_KINDS.filter((kind) => kind !== 'resource')

export type RelationDraft = {
  side: 'provides' | 'consumes'
  kind: MeshKind
  identity: string
  target: TargetChoice | null
  targetVersion: string
  version: string
  evidence: string
  note: string
}

const EMPTY: RelationDraft = { side: 'consumes', kind: 'http', identity: '', target: null, targetVersion: '', version: '', evidence: '', note: '' }

/**
 * Adds a relation to a project's mesh file: something it provides, or something it consumes from
 * the system a lookup picks. With `resource`, a resource it uses or owns (no target: a resource
 * is a node of its own).
 */
export function RelationDialog({
  open,
  onOpenChange,
  selection,
  systemName,
  resource = false,
  initial,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  selection: MeshWriteSelection
  systemName: string
  resource?: boolean
  initial?: Partial<RelationDraft>
}) {
  const { t } = useTranslation()
  return (
    <Shell open={open} onOpenChange={onOpenChange} title={t(resource ? 'mesh.relation.resourceTitle' : 'mesh.relation.title')} description={t('mesh.relation.body', { system: systemName, file: MESH_FILE })}>
      <RelationForm selection={selection} resource={resource} initial={initial} onDone={() => onOpenChange(false)} />
    </Shell>
  )
}

function RelationForm({ selection, resource, initial, onDone }: { selection: MeshWriteSelection; resource: boolean; initial?: Partial<RelationDraft>; onDone: () => void }) {
  const { t } = useTranslation()
  const id = useId()
  const edit = useMeshEdit()
  const [draft, setDraft] = useState<RelationDraft>({ ...EMPTY, ...(resource ? { kind: 'resource' } : {}), ...initial })
  const [error, setError] = useState<string | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const [registering, setRegistering] = useState<string | null>(null)
  const set = (changes: Partial<RelationDraft>) => {
    setDraft((current) => ({ ...current, ...changes }))
    setError(null)
    setRefusal(null)
  }
  const kind = resource ? 'resource' : draft.kind
  const targeted = draft.side === 'consumes' && kind !== 'resource'

  const write = (next: RelationDraft, confirm: string[] = []) => {
    const identity = next.identity.trim()
    if (!identity) return setError(t('mesh.relation.identityRequired'))
    if (targeted && !next.target) return setError(t('mesh.relation.targetRequired'))
    const evidence = parseEvidence(next.evidence)
    const input: MeshSaveInput = {
      side: next.side,
      kind,
      identity,
      ...(targeted && next.target ? targetInput(next.target) : {}),
      ...(targeted && next.targetVersion.trim() ? { target_version: next.targetVersion.trim() } : {}),
      ...(next.version.trim() ? { version: next.version.trim() } : {}),
      ...(evidence ? { evidence: [evidence] } : {}),
      ...(next.note.trim() ? { note: next.note.trim() } : {}),
      ...(confirm.length ? { confirm_distinct: confirm } : {}),
    }
    const query = kind === 'resource' ? identity : next.target?.remote ? (next.target.name ?? '') : (next.target?.id ?? '')
    void edit.save(selection, input, true).then((outcome: Outcome) => {
      if (outcome.ok) return onDone()
      setRefusal({ message: outcome.message, conflict: outcome.conflict, query })
    })
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    write(draft)
  }
  const choose = (system: MeshKnown) => {
    const next = kind === 'resource' ? { ...draft, identity: onServer(draft.identity.trim(), system.id) } : { ...draft, target: choiceOf(system) }
    setDraft(next)
    setRefusal(null)
    write(next)
  }

  return (
    <>
      <form onSubmit={submit} noValidate className="contents">
        <DialogBody className="grid gap-4">
          <div className="grid gap-1.5">
            <span id={`${id}-side`} className="text-sm font-medium">
              {t('mesh.relation.side')}
            </span>
            <Segmented aria-labelledby={`${id}-side`} value={draft.side} onValueChange={(v) => set({ side: v as RelationDraft['side'] })} className="w-fit">
              {(['consumes', 'provides'] as const).map((side) => (
                <SegmentedItem key={side} value={side}>
                  {t(resource ? `mesh.relation.resourceSides.${side}` : `mesh.relation.sides.${side}`)}
                </SegmentedItem>
              ))}
            </Segmented>
            <p className="text-sm text-fg-muted">{t(resource ? `mesh.relation.resourceHelp.${draft.side}` : `mesh.relation.help.${draft.side}`)}</p>
          </div>
          {!resource && (
            <Field id={`${id}-kind`} label={t('mesh.relation.kind')}>
              <Select value={draft.kind} onValueChange={(v) => set({ kind: v as MeshKind })}>
                <SelectTrigger id={`${id}-kind`} aria-label={t('mesh.relation.kind')}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {RELATION_KINDS.map((k) => (
                    <SelectItem key={k} value={k}>
                      {t(`mesh.kinds.${k}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
          )}
          <Field id={`${id}-identity`} label={t(resource ? 'mesh.relation.resource' : 'mesh.relation.identity')} hint={t('mesh.relation.example', { example: IDENTITY_EXAMPLES[kind] })}>
            <Input
              id={`${id}-identity`}
              value={draft.identity}
              autoComplete="off"
              spellCheck={false}
              className="font-mono"
              placeholder={IDENTITY_EXAMPLES[kind]}
              aria-describedby={`${id}-identity-hint`}
              onChange={(e) => set({ identity: e.target.value })}
            />
          </Field>
          {targeted && (
            <div className="grid gap-1.5">
              <label htmlFor={`${id}-target`} className="text-sm font-medium">
                {t('mesh.relation.target')}
              </label>
              <TargetPicker id={`${id}-target`} value={draft.target} onChange={(target) => set({ target })} own={selection.project} onRegister={(name) => setRegistering(name)} />
              {draft.target && (
                <Field id={`${id}-target-version`} label={t('mesh.relation.targetVersion')}>
                  <Input id={`${id}-target-version`} value={draft.targetVersion} autoComplete="off" spellCheck={false} className="font-mono" onChange={(e) => set({ targetVersion: e.target.value })} />
                </Field>
              )}
            </div>
          )}
          {kind === 'package' && (
            <Field id={`${id}-version`} label={t('mesh.relation.version')}>
              <Input id={`${id}-version`} value={draft.version} autoComplete="off" spellCheck={false} className="font-mono" placeholder="^2.1" onChange={(e) => set({ version: e.target.value })} />
            </Field>
          )}
          <Field id={`${id}-evidence`} label={t('mesh.relation.evidence')} hint={t('mesh.relation.evidenceHint')}>
            <Input id={`${id}-evidence`} value={draft.evidence} autoComplete="off" spellCheck={false} className="font-mono" placeholder="src/clients/orders.ts:42" onChange={(e) => set({ evidence: e.target.value })} />
          </Field>
          <Field id={`${id}-note`} label={t('mesh.relation.note')}>
            <Input id={`${id}-note`} value={draft.note} placeholder={t('mesh.relation.notePlaceholder')} onChange={(e) => set({ note: e.target.value })} />
          </Field>
          {error && (
            <p role="alert" className="rounded-md bg-danger-soft px-3 py-2 text-sm text-danger">
              {error}
            </p>
          )}
          <Failure refusal={refusal} pending={edit.pending} onChoose={refusal?.conflict?.code === 'alias_conflicts' ? undefined : choose} onDistinct={(ids) => write(draft, ids)} />
        </DialogBody>
        <Actions onCancel={onDone} pending={edit.pending} />
      </form>
      <ExternalDialog
        open={registering !== null}
        onOpenChange={(next) => !next && setRegistering(null)}
        selection={selection}
        initialName={registering ?? ''}
        onDone={(target) => set({ target })}
      />
    </>
  )
}

type ExternalDraft = { name: string; id: string; aliases: string; note: string }

/**
 * Registers a system outside Graphit (a SaaS API, a partner, a legacy system) in a project's mesh
 * file, once: a name or host another registration already has is refused, and a similar one asks
 * whether it is the same system. `onDone` gets the system to point at: the new one, or the
 * existing one chosen instead.
 */
export function ExternalDialog({
  open,
  onOpenChange,
  selection,
  initialName = '',
  onDone,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  selection: MeshWriteSelection
  initialName?: string
  onDone?: (target: TargetChoice) => void
}) {
  const { t } = useTranslation()
  return (
    <Shell open={open} onOpenChange={onOpenChange} title={t('mesh.external.title')} description={t('mesh.external.body', { file: MESH_FILE })}>
      <ExternalForm
        selection={selection}
        initialName={initialName}
        onDone={(target) => {
          if (target) onDone?.(target)
          onOpenChange(false)
        }}
      />
    </Shell>
  )
}

function ExternalForm({ selection, initialName, onDone }: { selection: MeshWriteSelection; initialName: string; onDone: (target?: TargetChoice) => void }) {
  const { t } = useTranslation()
  const id = useId()
  const edit = useMeshEdit()
  const [draft, setDraft] = useState<ExternalDraft>({ name: initialName, id: '', aliases: '', note: '' })
  const [error, setError] = useState<string | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const set = (changes: Partial<ExternalDraft>) => {
    setDraft((current) => ({ ...current, ...changes }))
    setError(null)
    setRefusal(null)
  }
  const slug = externalSlug(draft.id || draft.name)

  const write = (confirm: string[] = []) => {
    const name = draft.name.trim()
    if (!name) return setError(t('mesh.external.nameRequired'))
    if (!slug) return setError(t('errors.invalid_identity'))
    const aliases = draft.aliases
      .split(/[,\s]+/)
      .map((a) => a.trim())
      .filter(Boolean)
    const input: MeshSaveInput = {
      side: 'external',
      identity: draft.id.trim() || name,
      name,
      ...(aliases.length ? { aliases } : {}),
      ...(draft.note.trim() ? { note: draft.note.trim() } : {}),
      ...(confirm.length ? { confirm_distinct: confirm } : {}),
    }
    void edit.save(selection, input, true).then((outcome) => {
      if (outcome.ok) return onDone({ id: `external:${slug}`, name, node: 'external', mapped: true })
      setRefusal({ message: outcome.message, conflict: outcome.conflict, query: name })
    })
  }

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault()
        // The form may sit in a dialog opened from another form: its submit stays here.
        event.stopPropagation()
        write()
      }}
      noValidate
      className="contents"
    >
      <DialogBody className="grid gap-4">
        <Field id={`${id}-name`} label={t('mesh.external.name')}>
          <Input id={`${id}-name`} value={draft.name} autoComplete="off" placeholder="Stripe" onChange={(e) => set({ name: e.target.value })} />
        </Field>
        <Field id={`${id}-id`} label={t('mesh.external.id')} hint={slug ? t('mesh.external.idHint', { node: `external:${slug}` }) : undefined}>
          <Input id={`${id}-id`} value={draft.id} autoComplete="off" spellCheck={false} className="font-mono" placeholder={externalSlug(draft.name) || 'stripe'} aria-describedby={`${id}-id-hint`} onChange={(e) => set({ id: e.target.value })} />
        </Field>
        <Field id={`${id}-aliases`} label={t('mesh.external.aliases')} hint={t('mesh.external.aliasesHint')}>
          <Input id={`${id}-aliases`} value={draft.aliases} autoComplete="off" spellCheck={false} className="font-mono" placeholder="api.stripe.com" aria-describedby={`${id}-aliases-hint`} onChange={(e) => set({ aliases: e.target.value })} />
        </Field>
        <Field id={`${id}-note`} label={t('mesh.external.note')}>
          <Input id={`${id}-note`} value={draft.note} placeholder={t('mesh.external.notePlaceholder')} onChange={(e) => set({ note: e.target.value })} />
        </Field>
        {error && (
          <p role="alert" className="rounded-md bg-danger-soft px-3 py-2 text-sm text-danger">
            {error}
          </p>
        )}
        <Failure refusal={refusal} pending={edit.pending} onChoose={(system) => onDone(choiceOf(system))} onDistinct={(ids) => write(ids)} />
      </DialogBody>
      <Actions onCancel={() => onDone()} pending={edit.pending} />
    </form>
  )
}

/**
 * Points a dependency at another system: the entry is saved with the new target, then the old one
 * removed. An entry without a target cannot be removed on its own (a delete without a target
 * takes every entry of that identity), so it is removed with the new one, which is saved again.
 */
export function RetargetDialog({
  open,
  onOpenChange,
  edge,
  selection,
  systemName,
  onRetargeted,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  edge: MeshEdge
  selection: MeshWriteSelection
  systemName: string
  /** The relation now points elsewhere (it has a new id). */
  onRetargeted?: () => void
}) {
  const { t } = useTranslation()
  return (
    <Shell open={open} onOpenChange={onOpenChange} title={t('mesh.retarget.title')} description={t('mesh.retarget.body', { identity: edge.identity, system: systemName, file: MESH_FILE })}>
      <RetargetForm
        edge={edge}
        selection={selection}
        onCancel={() => onOpenChange(false)}
        onDone={() => {
          onOpenChange(false)
          onRetargeted?.()
        }}
      />
    </Shell>
  )
}

function RetargetForm({ edge, selection, onDone, onCancel }: { edge: MeshEdge; selection: MeshWriteSelection; onDone: () => void; onCancel: () => void }) {
  const { t } = useTranslation()
  const id = useId()
  const edit = useMeshEdit()
  const [target, setTarget] = useState<TargetChoice | null>(null)
  const [targetVersion, setTargetVersion] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [refusal, setRefusal] = useState<Refusal | null>(null)
  const [registering, setRegistering] = useState<string | null>(null)

  const write = async (choice: TargetChoice | null, confirm: string[] = []) => {
    if (!choice) return setError(t('mesh.relation.targetRequired'))
    if (choice.id === edge.to?.system) return setError(t('mesh.retarget.same'))
    const input: MeshSaveInput = {
      side: 'consumes',
      kind: edge.kind,
      identity: edge.identity,
      ...targetInput(choice),
      ...(targetVersion.trim() ? { target_version: targetVersion.trim() } : {}),
      ...(edge.version ? { version: edge.version } : {}),
      ...(edge.evidence.length ? { evidence: edge.evidence.map((ev) => ({ path: ev.path, line: ev.start_line, end_line: ev.end_line })) } : {}),
      ...(edge.note ? { note: edge.note } : {}),
      ...(confirm.length ? { confirm_distinct: confirm } : {}),
    }
    const saved = await edit.save(selection, input, true)
    if (!saved.ok) return setRefusal({ message: saved.message, conflict: saved.conflict, query: choice.remote ? (choice.name ?? '') : choice.id })
    const old = { side: 'consumes' as const, kind: edge.kind, identity: edge.identity }
    const removed = edge.to ? await edit.remove(selection, { ...old, target: edge.to.system }, true) : await edit.remove(selection, old, true).then((outcome) => (outcome.ok ? edit.save(selection, input, true) : outcome))
    if (!removed.ok) return setRefusal({ message: t('mesh.retarget.partial', { reason: removed.message }), query: '' })
    onDone()
  }
  const choose = (system: MeshKnown) => {
    const next = choiceOf(system)
    setTarget(next)
    setRefusal(null)
    void write(next)
  }

  return (
    <>
      <form
        onSubmit={(event) => {
          event.preventDefault()
          void write(target)
        }}
        noValidate
        className="contents"
      >
        <DialogBody className="grid gap-4">
          <div className="grid gap-1.5">
            <label htmlFor={`${id}-target`} className="text-sm font-medium">
              {t('mesh.retarget.target')}
            </label>
            <TargetPicker
              id={`${id}-target`}
              value={target}
              onChange={(next) => {
                setTarget(next)
                setError(null)
                setRefusal(null)
              }}
              own={selection.project}
              onRegister={(name) => setRegistering(name)}
            />
          </div>
          {target && (
            <Field id={`${id}-target-version`} label={t('mesh.relation.targetVersion')}>
              <Input id={`${id}-target-version`} value={targetVersion} autoComplete="off" spellCheck={false} className="font-mono" onChange={(e) => setTargetVersion(e.target.value)} />
            </Field>
          )}
          {error && (
            <p role="alert" className="rounded-md bg-danger-soft px-3 py-2 text-sm text-danger">
              {error}
            </p>
          )}
          <Failure refusal={refusal} pending={edit.pending} onChoose={choose} onDistinct={(ids) => void write(target, ids)} />
        </DialogBody>
        <Actions onCancel={onCancel} pending={edit.pending} />
      </form>
      <ExternalDialog open={registering !== null} onOpenChange={(next) => !next && setRegistering(null)} selection={selection} initialName={registering ?? ''} onDone={(next) => setTarget(next)} />
    </>
  )
}
