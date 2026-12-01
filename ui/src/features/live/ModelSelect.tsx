import { useTranslation } from 'react-i18next'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'

// Radix Select items cannot have an empty value; this one stands for "" (the agent's default).
const AGENT_DEFAULT = '__agent_default__'

/** The models the default agent lists, after "Agent default" (sent as ""). */
export function ModelSelect({ id, models, value, onChange }: { id: string; models: Array<{ id: string; name: string }>; value: string; onChange: (model: string) => void }) {
  const { t } = useTranslation()
  return (
    <Select value={value || AGENT_DEFAULT} onValueChange={(next) => onChange(next === AGENT_DEFAULT ? '' : next)}>
      <SelectTrigger id={id}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={AGENT_DEFAULT}>{t('agent.modelDefault')}</SelectItem>
        {models.map((m) => (
          <SelectItem key={m.id} value={m.id}>
            {m.name}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}
