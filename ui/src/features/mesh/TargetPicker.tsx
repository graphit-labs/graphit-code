import { useEffect, useId, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { Globe, LoaderCircle, PackageSearch, X } from 'lucide-react'
import { useMeshLookup, type MeshKnown } from '@/api/mesh'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import { choiceOf, type TargetChoice } from './editing'

/** How long typing pauses before the lookup runs. */
const DEBOUNCE_MS = 250

function useDebounced(value: string, delay = DEBOUNCE_MS): string {
  const [settled, setSettled] = useState(value)
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), delay)
    return () => clearTimeout(timer)
  }, [value, delay])
  return settled
}

/**
 * Chooses the system a dependency uses from the registered ones: a lookup as you type, exact
 * matches first, then similar names flagged as maybe the same system. A project not installed
 * here is named by its id and name; an outside system not registered yet is registered first.
 */
export function TargetPicker({
  id,
  value,
  onChange,
  own,
  onRegister,
  invalid = false,
}: {
  id: string
  value: TargetChoice | null
  onChange: (choice: TargetChoice | null) => void
  /** The project being edited, never its own target. */
  own: string
  /** Opens the registration of an outside system, named after what was typed. */
  onRegister: (name: string) => void
  invalid?: boolean
}) {
  const { t } = useTranslation()
  const list = useId()
  const [text, setText] = useState('')
  const [open, setOpen] = useState(false)
  const [active, setActive] = useState(0)
  const [remote, setRemote] = useState(false)
  const [remoteId, setRemoteId] = useState('')
  const [remoteName, setRemoteName] = useState('')
  const query = useDebounced(text)
  const lookup = useMeshLookup(query, undefined, open && query.trim() !== '')
  const options = (query.trim() ? (lookup.data?.systems ?? []) : []).filter((s) => s.node !== 'resource' && s.id !== own)
  const searching = text.trim() !== '' && (text !== query || lookup.isFetching)

  if (value) {
    return (
      <div className="flex items-center gap-2 rounded-md border bg-surface-2 px-2.5 py-1.5" data-testid="mesh-target">
        <ChoiceText choice={value} />
        <Button variant="ghost" size="icon-sm" aria-label={t('mesh.picker.change')} onClick={() => onChange(null)}>
          <X />
        </Button>
      </div>
    )
  }

  if (remote) {
    const update = (nextId: string, nextName: string) => {
      setRemoteId(nextId)
      setRemoteName(nextName)
    }
    const confirm = () => {
      const pid = remoteId.trim()
      const pname = remoteName.trim()
      if (pid && pname) onChange({ id: pid, name: pname, node: 'project', mapped: false, remote: true })
    }
    return (
      <div className="grid gap-2 rounded-md border px-3 py-2">
        <p className="text-sm text-fg-muted">{t('mesh.picker.remoteHelp')}</p>
        <label className="grid gap-1 text-sm">
          <span className="font-medium">{t('mesh.picker.remoteId')}</span>
          <Input value={remoteId} className="font-mono" autoComplete="off" spellCheck={false} onChange={(e) => update(e.target.value, remoteName)} />
        </label>
        <label className="grid gap-1 text-sm">
          <span className="font-medium">{t('mesh.picker.remoteName')}</span>
          <Input value={remoteName} autoComplete="off" onChange={(e) => update(remoteId, e.target.value)} />
        </label>
        <div className="flex flex-wrap gap-2">
          <Button variant="primary" size="sm" disabled={!remoteId.trim() || !remoteName.trim()} onClick={confirm}>
            {t('mesh.picker.remoteUse')}
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setRemote(false)}>
            {t('mesh.picker.back')}
          </Button>
        </div>
      </div>
    )
  }

  const pick = (system: MeshKnown) => {
    onChange(choiceOf(system))
    setText('')
    setOpen(false)
  }
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'ArrowDown') {
      event.preventDefault()
      setOpen(true)
      setActive((i) => Math.min(i + 1, Math.max(options.length - 1, 0)))
    } else if (event.key === 'ArrowUp') {
      event.preventDefault()
      setActive((i) => Math.max(i - 1, 0))
    } else if (event.key === 'Enter' && open && options[active]) {
      event.preventDefault()
      pick(options[active])
    } else if (event.key === 'Escape' && open) {
      event.preventDefault()
      setOpen(false)
    }
  }
  const expanded = open && text.trim() !== ''

  return (
    <div className="grid gap-1.5">
      <div className="relative">
        <Input
          id={id}
          role="combobox"
          aria-expanded={expanded}
          aria-controls={list}
          aria-autocomplete="list"
          aria-invalid={invalid || undefined}
          aria-activedescendant={expanded && options[active] ? `${list}-${active}` : undefined}
          value={text}
          autoComplete="off"
          spellCheck={false}
          placeholder={t('mesh.picker.placeholder')}
          onChange={(e) => {
            setText(e.target.value)
            setActive(0)
            setOpen(true)
          }}
          onFocus={() => setOpen(true)}
          onBlur={() => setOpen(false)}
          onKeyDown={onKeyDown}
        />
        {expanded && (
          <ul id={list} role="listbox" aria-label={t('mesh.picker.results')} className="absolute inset-x-0 top-full z-30 mt-1 max-h-64 overflow-y-auto rounded-lg border bg-surface p-1 shadow-lg scrollbar-thin">
            {searching && options.length === 0 ? (
              <li role="presentation" className="flex items-center gap-2 px-2 py-1.5 text-sm text-fg-muted">
                <LoaderCircle aria-hidden className="size-3.5 animate-spin" />
                {t('mesh.picker.searching')}
              </li>
            ) : options.length === 0 ? (
              <li role="presentation" className="px-2 py-1.5 text-sm text-fg-muted">
                {t('mesh.picker.none')}
              </li>
            ) : (
              options.map((system, index) => (
                <li
                  key={system.id}
                  id={`${list}-${index}`}
                  role="option"
                  aria-selected={index === active}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => pick(system)}
                  onMouseEnter={() => setActive(index)}
                  className={cn('flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-sm', index === active && 'bg-surface-2')}
                >
                  <ChoiceText choice={choiceOf(system)} />
                  {system.match === 'similar' && <Badge tone="warning">{t('mesh.picker.similar')}</Badge>}
                </li>
              ))
            )}
          </ul>
        )}
      </div>
      <div className="flex flex-wrap gap-x-3 gap-y-1">
        <Button variant="link" size="sm" onClick={() => onRegister(text.trim())}>
          <Globe />
          {t('mesh.picker.register')}
        </Button>
        <Button variant="link" size="sm" onClick={() => setRemote(true)}>
          <PackageSearch />
          {t('mesh.picker.remote')}
        </Button>
      </div>
    </div>
  )
}

/** A chosen or offered system: its name, what it is and its id. */
export function ChoiceText({ choice }: { choice: TargetChoice }) {
  const { t } = useTranslation()
  const kind = choice.node === 'project' ? (choice.remote ? t('mesh.picker.notInstalled') : choice.mapped ? t('mesh.nodes.project') : t('mesh.unmapped.badge')) : t(`mesh.nodes.${choice.node}`)
  return (
    <span className="min-w-0 flex-1">
      <span className="block truncate font-medium">{choice.name ?? choice.id}</span>
      <span className="flex min-w-0 items-center gap-1.5 text-xs text-fg-muted">
        <span>{kind}</span>
        <span aria-hidden>·</span>
        <span className="truncate font-mono">{choice.id}</span>
      </span>
    </span>
  )
}
