import { Link } from 'react-router'
import { useTranslation } from 'react-i18next'
import { HeartPulse } from 'lucide-react'
import { useDocLint } from '@/api/queries'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'

/** What could be better in the docs: missing titles or descriptions, broken links, orphan and stale pages. */
export function DocHealth() {
  const { t } = useTranslation()
  const lint = useDocLint()
  if (lint.isPending || (lint.isSuccess && lint.data.state !== 'published')) return null
  const findings = lint.data?.findings ?? []
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button variant="ghost" size="sm" className="justify-start text-fg-muted">
          <HeartPulse />
          {findings.length === 0 ? t('docs.health.clean') : t('docs.health.count', { count: findings.length })}
        </Button>
      </PopoverTrigger>
      <PopoverContent className="grid max-h-[60dvh] w-[min(26rem,calc(100vw-2rem))] gap-2 overflow-y-auto p-3 scrollbar-thin">
        <p className="text-sm font-semibold">{t('docs.health.title')}</p>
        {lint.isError ? (
          <ErrorState compact message={errorMessage(lint.error, t)} onRetry={() => void lint.refetch()} />
        ) : findings.length === 0 ? (
          <p className="text-sm text-fg-muted">{t('docs.health.none')}</p>
        ) : (
          <ul className="grid gap-2 text-sm">
            {findings.map((finding, index) => (
              <li key={index} className="grid gap-0.5 rounded-md border p-2">
                {finding.location.slug ? (
                  <Link to={`/docs/${encodeURIComponent(finding.location.slug)}`} className="truncate font-mono text-xs text-accent hover:underline">
                    {finding.location.source_path?.replace(/^knowledge-source\/path\//, '') ?? finding.location.slug}
                  </Link>
                ) : null}
                <span>{t(`docs.health.code.${finding.code}`, { defaultValue: finding.message, field: finding.location.field ?? '' })}</span>
              </li>
            ))}
          </ul>
        )}
      </PopoverContent>
    </Popover>
  )
}
