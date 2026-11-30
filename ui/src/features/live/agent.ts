import type { TFunction } from 'i18next'
import type { AgentStatus } from '@/api/schemas'

/** Why the default agent cannot run, naming the agents that can ("Claude Code (claude), …"). */
export function agentReason(t: TFunction, agent: AgentStatus): string {
  const agents = agent.drivable
    .map((id) => {
      const name = t(`live.agents.${id}`, { defaultValue: id })
      return name === id ? id : `${name} (${id})`
    })
    .join(', ')
  const fallback = agent.message ?? t('agent.unavailableTitle', { agent: agent.name })
  return agent.unavailable ? t(`agent.unavailable.${agent.unavailable}`, { agent: agent.name, agents, defaultValue: fallback }) : fallback
}

/** The first candidate the agent offers; "" is the agent's own default and always valid. */
export function pickModel(models: Array<{ id: string }>, ...candidates: Array<string | null | undefined>): string {
  return candidates.find((m) => m === '' || (m !== null && m !== undefined && models.some((model) => model.id === m))) ?? ''
}
