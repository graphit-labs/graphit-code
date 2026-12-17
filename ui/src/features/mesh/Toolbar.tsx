import { useId, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { CircleHelp, Search } from 'lucide-react'
import { EDGE_STATUSES, MESH_KINDS, MESH_VERSION_MODES, type EdgeStatus, type MeshKind, type MeshVersionMode } from '@/api/mesh'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { cn } from '@/lib/utils'
import type { MeshNode } from './elements'
import { EdgeSample, KindSwatch } from './parts'

export function Toolbar({
  mode,
  onMode,
  kinds,
  onKinds,
  statuses,
  onStatuses,
  onClear,
  search,
  history,
}: {
  mode: MeshVersionMode
  onMode: (mode: MeshVersionMode) => void
  kinds: MeshKind[]
  onKinds: (kinds: MeshKind[]) => void
  statuses: EdgeStatus[]
  onStatuses: (statuses: EdgeStatus[]) => void
  onClear: () => void
  search: ReactNode
  history: ReactNode
}) {
  const { t } = useTranslation()
  const toggle = <T,>(list: T[], value: T) => (list.includes(value) ? list.filter((v) => v !== value) : [...list, value])
  return (
    <div className="mb-4 grid gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <div className="min-w-56 flex-1 basis-64">{search}</div>
        <Segmented aria-label={t('mesh.versionMode.label')} value={mode} onValueChange={(v) => onMode(v as MeshVersionMode)}>
          {MESH_VERSION_MODES.map((m) => (
            <SegmentedItem key={m} value={m}>
              {t(`mesh.versionMode.${m}`)}
            </SegmentedItem>
          ))}
        </Segmented>
        {history}
        <Legend />
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <div role="group" aria-label={t('mesh.filters.kinds')} className="flex flex-wrap gap-1.5">
          {MESH_KINDS.map((kind) => (
            <Chip key={kind} on={kinds.includes(kind)} onClick={() => onKinds(toggle(kinds, kind))}>
              <KindSwatch kind={kind} />
              {t(`mesh.kinds.${kind}`)}
            </Chip>
          ))}
        </div>
        <div role="group" aria-label={t('mesh.filters.statuses')} className="flex flex-wrap gap-1.5">
          {EDGE_STATUSES.map((status) => (
            <Chip key={status} on={statuses.includes(status)} onClick={() => onStatuses(toggle(statuses, status))}>
              {t(`mesh.statuses.${status}`)}
            </Chip>
          ))}
        </div>
        {(kinds.length > 0 || statuses.length > 0) && (
          <Button variant="link" size="sm" onClick={onClear}>
            {t('mesh.filters.clear')}
          </Button>
        )}
      </div>
    </div>
  )
}

function Chip({ on, onClick, children }: { on: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-pressed={on}
      onClick={onClick}
      className={cn(
        'inline-flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-sm font-medium text-fg-muted hover:text-fg pointer-coarse:h-11',
        on && 'border-accent bg-accent-soft text-accent-soft-fg hover:text-accent-soft-fg',
      )}
    >
      {children}
    </button>
  )
}

function Legend() {
  const { t } = useTranslation()
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="ghost" size="sm">
          <CircleHelp />
          {t('mesh.legend.title')}
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80" aria-label={t('mesh.legend.title')}>
        <p className="mb-2 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.legend.kinds')}</p>
        <ul className="mb-3 grid grid-cols-2 gap-x-3 gap-y-1.5 text-sm">
          {MESH_KINDS.map((kind) => (
            <li key={kind} className="flex items-center gap-2">
              <EdgeSample status="resolved" kind={kind} />
              {t(`mesh.kinds.${kind}`)}
            </li>
          ))}
        </ul>
        <p className="mb-2 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.legend.statuses')}</p>
        <ul className="mb-3 grid gap-1.5 text-sm">
          {EDGE_STATUSES.map((status) => (
            <li key={status} className="flex items-start gap-2">
              <span className="mt-1.5">
                <EdgeSample status={status} kind="http" />
              </span>
              <span>
                <span className="font-medium">{t(`mesh.statuses.${status}`)}</span>
                <span className="text-fg-muted"> · {t(`mesh.statusHelp.${status}`)}</span>
              </span>
            </li>
          ))}
        </ul>
        <p className="mb-2 text-xs font-semibold uppercase tracking-wide text-fg-muted">{t('mesh.legend.nodes')}</p>
        <ul className="grid gap-1.5 text-sm">
          <li className="flex items-center gap-2">
            <span aria-hidden className="h-4 w-7 rounded-sm border-[1.5px] border-border-strong bg-surface" />
            {t('mesh.legend.system')}
          </li>
          <li className="flex items-center gap-2">
            <span aria-hidden className="h-4 w-7 rounded-sm border-[1.5px] border-dashed border-fg-subtle bg-surface-2" />
            {t('mesh.legend.restricted')}
          </li>
          <li className="flex items-center gap-2">
            <span aria-hidden className="h-4 w-7 rounded-[40%/50%] border-2 border-mesh-resource bg-surface" />
            {t('mesh.legend.resource')}
          </li>
          <li className="flex items-center gap-2">
            <span aria-hidden className="h-4 w-7 rounded-sm border-[1.5px] border-dashed border-fg-subtle bg-surface-2" />
            {t('mesh.legend.unmapped')}
          </li>
          <li className="flex items-center gap-2">
            <span aria-hidden className="h-4 w-7 rounded-sm border-2 border-dotted border-fg-subtle bg-surface-2" />
            {t('mesh.legend.external')}
          </li>
          <li className="flex items-center gap-2">
            <span aria-hidden className="h-4 w-7 rounded-sm border-[1.5px] border-dashed border-fg-subtle" />
            {t('mesh.legend.outside')}
          </li>
        </ul>
      </PopoverContent>
    </Popover>
  )
}

/** Finds a system by name, alias or id and focuses it on the graph. */
export function SystemSearch({ find, onPick }: { find: (text: string) => MeshNode[]; onPick: (node: MeshNode) => void }) {
  const { t } = useTranslation()
  const id = useId()
  const [text, setText] = useState('')
  const [open, setOpen] = useState(false)
  const [active, setActive] = useState(0)
  const matches = find(text)
  const expanded = open && text.trim().length > 0
  const pick = (node: MeshNode) => {
    onPick(node)
    setText('')
    setOpen(false)
  }
  return (
    <div className="relative">
      <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
      <Input
        type="search"
        role="combobox"
        aria-label={t('mesh.search.label')}
        aria-expanded={expanded}
        aria-controls={`${id}-list`}
        aria-autocomplete="list"
        aria-activedescendant={expanded && matches[active] ? `${id}-${active}` : undefined}
        placeholder={t('mesh.search.placeholder')}
        value={text}
        className="pl-8"
        onChange={(e) => {
          setText(e.target.value)
          setActive(0)
          setOpen(true)
        }}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown') {
            e.preventDefault()
            setActive((a) => Math.min(a + 1, Math.max(matches.length - 1, 0)))
          } else if (e.key === 'ArrowUp') {
            e.preventDefault()
            setActive((a) => Math.max(a - 1, 0))
          } else if (e.key === 'Enter') {
            e.preventDefault()
            const match = matches[active]
            if (match) pick(match)
          } else if (e.key === 'Escape') setOpen(false)
        }}
      />
      {expanded && (
        <ul id={`${id}-list`} role="listbox" aria-label={t('mesh.search.results')} className="absolute inset-x-0 top-full z-30 mt-1 max-h-72 overflow-y-auto rounded-lg border bg-surface p-1 shadow-lg scrollbar-thin">
          {matches.length === 0 ? (
            <li className="px-2 py-1.5 text-sm text-fg-muted">{t('mesh.search.none')}</li>
          ) : (
            matches.map((node, index) => (
              <li
                key={node.key}
                id={`${id}-${index}`}
                role="option"
                aria-selected={index === active}
                // Keep focus in the input so blur does not close the list before the click lands.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => pick(node)}
                className={cn('flex cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-base', index === active && 'bg-surface-2', node.anonymous && 'italic text-fg-muted')}
              >
                <span className={cn('truncate', node.type === 'resource' && 'font-mono text-sm')}>{node.label}</span>
                {node.version ? (
                  <span className="ml-auto shrink-0 font-mono text-xs text-fg-subtle">{node.version}</span>
                ) : node.unmapped ? (
                  <span className="ml-auto shrink-0 text-xs text-fg-subtle">{t('mesh.unmapped.badge')}</span>
                ) : (
                  node.type !== 'project' && <span className="ml-auto shrink-0 text-xs text-fg-subtle">{node.engine ?? t(`mesh.nodes.${node.type}`)}</span>
                )}
              </li>
            ))
          )}
        </ul>
      )}
    </div>
  )
}
