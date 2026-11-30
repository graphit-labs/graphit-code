import { useTranslation } from 'react-i18next'
import { Bot } from 'lucide-react'
import type { AgentStatus } from '@/api/schemas'
import { EmptyState } from '@/components/ui/states'
import { agentReason } from './agent'

/** The default agent cannot run Live, Ask or Dream: say why and which agents can. */
export function AgentUnavailable({ agent, compact, className }: { agent: AgentStatus; compact?: boolean; className?: string }) {
  const { t } = useTranslation()
  return (
    <EmptyState compact={compact} className={className} icon={<Bot />} title={t('agent.unavailableTitle', { agent: agent.name })}>
      {agentReason(t, agent)}
    </EmptyState>
  )
}
