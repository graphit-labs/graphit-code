import { useTranslation } from 'react-i18next'
import { Bot, MessagesSquare, Monitor, SquareTerminal } from 'lucide-react'
import type { AnswerOrigin } from '@/api/schemas'
import { Badge } from '@/components/ui/badge'

/** Where an Answer came from: a Live search turn, an agent, the command line or the web UI. */
export function OriginBadge({ origin }: { origin: AnswerOrigin }) {
  const { t } = useTranslation()
  switch (origin.kind) {
    case 'live':
      return (
        <Badge tone="info">
          <MessagesSquare aria-hidden />
          {t('answers.origin.live')}
        </Badge>
      )
    case 'agent':
      return (
        <Badge tone="neutral">
          <Bot aria-hidden />
          {t('answers.origin.agent', { agent: t(`live.agents.${origin.binding}`, { defaultValue: origin.binding }) })}
        </Badge>
      )
    case 'cli':
      return (
        <Badge tone="neutral">
          <SquareTerminal aria-hidden />
          {t('answers.origin.cli')}
        </Badge>
      )
    case 'ui':
      return (
        <Badge tone="neutral">
          <Monitor aria-hidden />
          {t('answers.origin.ui')}
        </Badge>
      )
  }
}
