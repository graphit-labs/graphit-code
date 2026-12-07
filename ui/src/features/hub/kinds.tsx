import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { BookOpen, Bot, Braces, FileCode2, GitCommitHorizontal, Languages, ListChecks, MessagesSquare, Plug, Scale, SquareTerminal, Workflow, Zap, type LucideIcon } from 'lucide-react'
import { useFeature } from '@/api/queries'
import { NATIVE_BINDINGS, type NativeBinding } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { Button, type ButtonProps } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { cn } from '@/lib/utils'
import { liveHref, type LiveRelease } from './lib'

/* Shared pieces of the Hub area: kind badges, the agent choice, the Live search link. */

const ICONS: Record<string, LucideIcon> = {
  skill: ListChecks,
  command: SquareTerminal,
  workflow: Workflow,
  agent: Bot,
  rule: Scale,
  mcp: Plug,
  language: Languages,
  power: Zap,
  hook: GitCommitHorizontal,
  ast: Braces,
  knowledge: BookOpen,
}

export function KindIcon({ kind, className }: { kind: string; className?: string }) {
  const Icon = ICONS[kind] ?? FileCode2
  return <Icon aria-hidden className={className} />
}

export function KindBadge({ kind }: { kind: string }) {
  const { t } = useTranslation()
  return (
    <Badge tone={kind === 'ast' || kind === 'knowledge' ? 'info' : 'outline'}>
      <KindIcon kind={kind} />
      {t(`hub.kind.${kind}`, { defaultValue: kind })}
    </Badge>
  )
}

export function BindingSelect({ value, onChange, id, className }: { value: NativeBinding; onChange: (value: NativeBinding) => void; id?: string; className?: string }) {
  const { t } = useTranslation()
  return (
    <Select value={value} onValueChange={(next) => onChange(next as NativeBinding)}>
      <SelectTrigger id={id} className={cn('h-8 w-36 pointer-coarse:h-11', className)} aria-label={id ? undefined : t('hub.agent')}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {NATIVE_BINDINGS.map((b) => (
          <SelectItem key={b} value={b}>
            {t(`hub.bindings.${b}`, { defaultValue: b })}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

/**
 * Opens Live search with this release picked. `name` makes it an icon button labelled for that
 * artifact (in lists); without it the button says what it does. Hidden when Live is off.
 */
export function AskLive({ release, name, variant = 'secondary' }: { release: LiveRelease; name?: string; variant?: ButtonProps['variant'] }) {
  const { t } = useTranslation()
  const live = useFeature('live')
  if (!live) return null
  if (name) {
    const label = t('hub.read.askLiveAbout', { name })
    return (
      <Tooltip content={label}>
        <Button asChild size="icon" variant="ghost" className="shrink-0">
          <Link to={liveHref(release)} aria-label={label}>
            <MessagesSquare />
          </Link>
        </Button>
      </Tooltip>
    )
  }
  return (
    <Button asChild size="sm" variant={variant}>
      <Link to={liveHref(release)}>
        <MessagesSquare />
        {t('hub.read.askLive')}
      </Link>
    </Button>
  )
}
