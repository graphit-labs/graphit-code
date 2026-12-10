import { useId, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Bot, Database, FileCode2, Globe, Pencil, Plus, Trash2, X } from 'lucide-react'
import { isEmptyMeshFile, MESH_FILE, targetNode, useMeshFile, type MeshDeleteInput, type MeshEntry, type MeshExternal, type MeshFile, type MeshWriteSelection } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { ConfirmDialog } from '@/components/ui/confirm-dialog'
import { Input } from '@/components/ui/input'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { ConflictNotice } from './Conflict'
import { ExternalDialog, RelationDialog } from './dialogs'
import { useMeshEdit, type Conflict } from './editing'
import { EvidenceText, KindSwatch, OriginBadge } from './parts'

/** One entry to delete, with what the confirmation says about it. */
type Pending = { input: MeshDeleteInput; label: string }

type Adding = 'relation' | 'resource' | 'external' | null

/**
 * The selected local project's `.graphit/mesh.yaml`, which agents keep current as they work:
 * its description and aliases, what it provides and consumes, the resources it uses or owns and
 * the outside systems it registers. Each can be removed and new ones added; a write that may
 * mean a system already registered asks which. Local scope only.
 */
export function MeshEditor({ selection, systemName }: { selection: MeshWriteSelection; systemName: string }) {
  const { t } = useTranslation()
  const query = useMeshFile(selection.project, selection.version)
  const edit = useMeshEdit()
  const [adding, setAdding] = useState<Adding>(null)
  const [pending, setPending] = useState<Pending | null>(null)
  const file = query.data?.file ?? MESH_FILE
  const mesh = query.data?.mesh
  const write = { ...selection, version: selection.version ?? query.data?.version }

  return (
    <section aria-labelledby="mesh-editor-title" className="mt-4 border-t pt-4">
      <div className="mb-2 flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <h3 id="mesh-editor-title" className="text-xs font-semibold uppercase tracking-wide text-fg-muted">
            {t('mesh.editor.title')}
          </h3>
          <p className="mt-0.5 flex items-center gap-1 text-xs text-fg-subtle">
            <FileCode2 aria-hidden className="size-3" />
            <code className="font-mono">{file}</code>
          </p>
        </div>
      </div>
      <p className="mb-3 text-xs text-fg-muted">{t('mesh.editor.help')}</p>

      {query.isPending ? (
        <SkeletonList rows={3} label={t('common.loading')} />
      ) : query.isError ? (
        <ErrorState compact message={errorMessage(query.error, t)} onRetry={() => void query.refetch()} retrying={query.isFetching} />
      ) : (
        <div className="grid gap-4">
          <Description selection={write} value={mesh!.description} />
          <Aliases selection={write} aliases={mesh!.aliases} onDelete={(alias) => setPending({ input: { side: 'alias', identity: alias }, label: alias })} />
          {isEmptyMeshFile(mesh!) ? (
            <div className="rounded-md border border-dashed">
              <EmptyState
                compact
                icon={<Bot />}
                title={t('mesh.editor.empty.title')}
                action={
                  <Button variant="primary" size="sm" onClick={() => setAdding('relation')}>
                    <Plus />
                    {t('mesh.editor.empty.add')}
                  </Button>
                }
              >
                {t('mesh.editor.empty.body')}
              </EmptyState>
            </div>
          ) : (
            <Entries mesh={mesh!} onDelete={setPending} />
          )}
          <div className="flex flex-wrap gap-2">
            <Button variant="secondary" size="sm" onClick={() => setAdding('relation')}>
              <Plus />
              {t('mesh.editor.addRelation')}
            </Button>
            <Button variant="secondary" size="sm" onClick={() => setAdding('resource')}>
              <Database />
              {t('mesh.editor.addResource')}
            </Button>
            <Button variant="secondary" size="sm" onClick={() => setAdding('external')}>
              <Globe />
              {t('mesh.editor.addExternal')}
            </Button>
          </div>
        </div>
      )}

      <RelationDialog open={adding === 'relation' || adding === 'resource'} resource={adding === 'resource'} onOpenChange={(open) => !open && setAdding(null)} selection={write} systemName={systemName} />
      <ExternalDialog open={adding === 'external'} onOpenChange={(open) => !open && setAdding(null)} selection={write} />
      <ConfirmDialog
        open={!!pending}
        onOpenChange={(open) => !open && setPending(null)}
        title={t('mesh.editor.deleteTitle')}
        impact={t('mesh.editor.deleteImpact', { identity: pending?.label ?? '', file, system: systemName })}
        confirmLabel={t('common.delete')}
        pending={edit.pending}
        onConfirm={() => {
          if (!pending) return
          void edit.remove(write, pending.input).then(() => setPending(null))
        }}
      />
    </section>
  )
}

function Description({ selection, value }: { selection: MeshWriteSelection; value: string | undefined }) {
  const { t } = useTranslation()
  const id = useId()
  const edit = useMeshEdit()
  const [editing, setEditing] = useState(false)
  const [text, setText] = useState('')
  const save = (event: FormEvent) => {
    event.preventDefault()
    void edit.save(selection, { side: 'description', identity: text.trim() }).then((outcome) => outcome.ok && setEditing(false))
  }
  return (
    <div>
      <h4 id={`${id}-title`} className="mb-1 text-xs font-medium text-fg-muted">
        {t('mesh.editor.description')}
      </h4>
      {editing ? (
        <form onSubmit={save} className="flex items-center gap-2">
          <Input aria-labelledby={`${id}-title`} value={text} autoFocus placeholder={t('mesh.editor.descriptionPlaceholder')} onChange={(e) => setText(e.target.value)} />
          <Button variant="primary" size="sm" type="submit" disabled={edit.pending}>
            {t('common.save')}
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setEditing(false)}>
            {t('common.cancel')}
          </Button>
        </form>
      ) : (
        <div className="flex items-start gap-2">
          <p className={value ? 'min-w-0 flex-1 text-sm' : 'min-w-0 flex-1 text-sm text-fg-subtle'}>{value ?? t('mesh.editor.noDescription')}</p>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t('mesh.editor.editDescription')}
            onClick={() => {
              setText(value ?? '')
              setEditing(true)
            }}
          >
            <Pencil />
          </Button>
        </div>
      )}
    </div>
  )
}

function Aliases({ selection, aliases, onDelete }: { selection: MeshWriteSelection; aliases: string[]; onDelete: (alias: string) => void }) {
  const { t } = useTranslation()
  const id = useId()
  const edit = useMeshEdit()
  const [text, setText] = useState('')
  const [refusal, setRefusal] = useState<{ message: string; conflict?: Conflict; query: string } | null>(null)
  const add = (confirm: string[] = []) => {
    const alias = text.trim()
    if (!alias) return
    void edit.save(selection, { side: 'alias', identity: alias, ...(confirm.length ? { confirm_distinct: confirm } : {}) }, true).then((outcome) => {
      if (outcome.ok) {
        setText('')
        setRefusal(null)
      } else setRefusal({ message: outcome.message, conflict: outcome.conflict, query: alias })
    })
  }
  return (
    <div>
      <h4 id={`${id}-title`} className="mb-1 text-xs font-medium text-fg-muted">
        {t('mesh.editor.aliases')}
      </h4>
      {aliases.length > 0 ? (
        <ul aria-labelledby={`${id}-title`} className="mb-2 flex flex-wrap gap-1.5">
          {aliases.map((alias) => (
            <li key={alias} className="inline-flex items-center gap-0.5 rounded-sm border bg-surface-2 py-0.5 pl-2 pr-0.5 font-mono text-xs">
              {alias}
              <Button variant="ghost" size="icon-sm" className="size-5" aria-label={t('mesh.editor.removeAlias', { alias })} onClick={() => onDelete(alias)}>
                <X />
              </Button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="mb-2 text-sm text-fg-subtle">{t('mesh.editor.noAliases')}</p>
      )}
      <form
        className="flex items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault()
          add()
        }}
      >
        <Input
          aria-label={t('mesh.editor.newAlias')}
          value={text}
          autoComplete="off"
          spellCheck={false}
          className="font-mono"
          placeholder="orders.internal"
          onChange={(e) => {
            setText(e.target.value)
            setRefusal(null)
          }}
        />
        <Button variant="secondary" size="sm" type="submit" disabled={edit.pending || !text.trim()}>
          {t('mesh.editor.addAlias')}
        </Button>
      </form>
      {refusal && (
        <div className="mt-2">
          {refusal.conflict ? (
            <ConflictNotice conflict={refusal.conflict} query={refusal.query} onDistinct={(ids) => add(ids)} pending={edit.pending} />
          ) : (
            <p role="alert" className="rounded-md bg-danger-soft px-3 py-2 text-sm text-danger">
              {refusal.message}
            </p>
          )}
        </div>
      )}
    </div>
  )
}

function Entries({ mesh, onDelete }: { mesh: MeshFile; onDelete: (pending: Pending) => void }) {
  const { t } = useTranslation()
  const named = (externals: MeshExternal[], entry: MeshEntry) => {
    const target = entry.target
    if (!target) return undefined
    if (target.external) return externals.find((e) => e.id === target.external)?.name ?? target.external
    const name = target.name ?? target.project
    return target.version ? `${name}@${target.version}` : name
  }
  const remove = (side: 'provides' | 'consumes', entry: MeshEntry) => () => {
    const target = targetNode(entry.target)
    onDelete({ input: { side, kind: entry.kind, identity: entry.identity, ...(target ? { target } : {}) }, label: entry.identity })
  }
  const resources = [...mesh.provides.map((entry) => ['provides', entry] as const), ...mesh.consumes.map((entry) => ['consumes', entry] as const)].filter(([, entry]) => entry.kind === 'resource')
  const groups = [
    { key: 'provides' as const, entries: mesh.provides.filter((e) => e.kind !== 'resource') },
    { key: 'consumes' as const, entries: mesh.consumes.filter((e) => e.kind !== 'resource') },
  ]
  return (
    <>
      {groups.map(({ key, entries }) => (
        <Group key={key} title={t(`mesh.editor.groups.${key}`)} empty={t(`mesh.editor.none.${key}`)} count={entries.length}>
          {entries.map((entry) => {
            const target = named(mesh.externals, entry)
            return (
              <Row key={`${entry.kind}:${entry.identity}:${targetNode(entry.target) ?? ''}`} label={entry.identity} onDelete={remove(key, entry)}>
                <EntryText entry={entry}>
                  {target && (
                    <span>
                      {t('mesh.edge.to')} <span className="font-medium text-fg">{target}</span>
                    </span>
                  )}
                </EntryText>
              </Row>
            )
          })}
        </Group>
      ))}
      <Group title={t('mesh.editor.groups.resources')} empty={t('mesh.editor.none.resources')} count={resources.length}>
        {resources.map(([side, entry]) => (
          <Row key={`${side}:${entry.identity}`} label={entry.identity} onDelete={remove(side, entry)}>
            <EntryText entry={entry}>
              <Badge tone="outline">{t(`mesh.relation.resourceSides.${side}`)}</Badge>
            </EntryText>
          </Row>
        ))}
      </Group>
      <Group title={t('mesh.editor.groups.externals')} empty={t('mesh.editor.none.externals')} count={mesh.externals.length}>
        {mesh.externals.map((external) => (
          <Row key={external.id} label={external.name} onDelete={() => onDelete({ input: { side: 'external', identity: external.id }, label: external.name })}>
            <span className="block font-medium">{external.name}</span>
            <span className="mt-0.5 flex flex-wrap items-center gap-1.5 text-xs text-fg-muted">
              <span className="font-mono">external:{external.id}</span>
              {external.aliases.map((alias) => (
                <Badge key={alias} tone="outline" className="font-mono">
                  {alias}
                </Badge>
              ))}
            </span>
            {external.note && <span className="mt-1 block text-xs text-fg-muted">{external.note}</span>}
          </Row>
        ))}
      </Group>
    </>
  )
}

function Group({ title, empty, count, children }: { title: string; empty: string; count: number; children: ReactNode }) {
  return (
    <div>
      <h4 className="mb-1 text-xs font-medium text-fg-muted">
        {title} <span className="tabular font-normal text-fg-subtle">{count}</span>
      </h4>
      {count === 0 ? (
        <p className="text-sm text-fg-subtle">{empty}</p>
      ) : (
        <ul aria-label={title} className="divide-y rounded-md border">
          {children}
        </ul>
      )}
    </div>
  )
}

function Row({ label, onDelete, children }: { label: string; onDelete: () => void; children: ReactNode }) {
  const { t } = useTranslation()
  return (
    <li className="flex items-start gap-2 px-3 py-2">
      <div className="min-w-0 flex-1">{children}</div>
      <Button variant="danger-ghost" size="icon-sm" aria-label={t('mesh.editor.delete', { identity: label })} onClick={onDelete}>
        <Trash2 />
      </Button>
    </li>
  )
}

function EntryText({ entry, children }: { entry: MeshEntry; children?: ReactNode }) {
  const { t } = useTranslation()
  return (
    <>
      <span className="flex min-w-0 items-center gap-1.5">
        <KindSwatch kind={entry.kind} className="size-2" />
        <span className="break-all font-mono text-sm">{entry.identity}</span>
      </span>
      <span className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-fg-muted">
        <Badge tone="outline">{t(`mesh.kinds.${entry.kind}`)}</Badge>
        <OriginBadge origin={entry.origin} />
        {entry.version && <Badge className="font-mono">{entry.version}</Badge>}
        {children}
      </span>
      {entry.evidence.length > 0 && (
        <span className="mt-1 flex flex-wrap gap-x-2">
          {entry.evidence.map((ev, index) => (
            <EvidenceText key={index} evidence={ev} />
          ))}
        </span>
      )}
      {entry.note && <span className="mt-1 block text-xs text-fg-muted">{entry.note}</span>}
    </>
  )
}
