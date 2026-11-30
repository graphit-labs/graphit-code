import { useTranslation } from 'react-i18next'
import { BookOpen, Bot, Braces, FileCode2, Languages, ListChecks, Plug, Scale, SquareTerminal, Workflow, Zap, type LucideIcon } from 'lucide-react'
import { NATIVE_BINDINGS, type NativeBinding } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { cn } from '@/lib/utils'

/* Shared pieces of the Hub area: kind badges, the agent choice, file paths to preview. */

const ICONS: Record<string, LucideIcon> = {
  skill: ListChecks,
  command: SquareTerminal,
  workflow: Workflow,
  agent: Bot,
  rule: Scale,
  mcp: Plug,
  language: Languages,
  power: Zap,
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
