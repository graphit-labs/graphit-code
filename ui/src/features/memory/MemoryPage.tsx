import { useDeferredValue, useState } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { useTranslation } from 'react-i18next'
import { Brain, MousePointerClick, Plus, Search, X } from 'lucide-react'
import { useFeature, useMemories, type MemoryFilter, type MemoryScope } from '@/api/queries'
import { memoryClass, type MemoryClass } from '@/api/schemas'
import { InlineMarkdown } from '@/components/markdown'
import { BackLink } from '@/components/page'
import { useProject } from '@/app/project'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { RelativeTime } from '@/components/ui/relative-time'
import { Segmented, SegmentedItem } from '@/components/ui/segmented'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { SkeletonList } from '@/components/ui/skeleton'
import { EmptyState, ErrorState } from '@/components/ui/states'
import { errorMessage } from '@/lib/errors'
import { useIsDesktop } from '@/lib/use-media'
import { cn } from '@/lib/utils'
import { MemoryBadges } from './MemoryBadges'
import { MemoryDetail } from './MemoryDetail'
import { MemoryEditor } from './MemoryEditor'

type Marker = 'all' | 'mandatory' | 'important'

/**
 * Memory: what agents and people decided to remember, for this project or for you personally.
 * Search, filter, read and curate. List and detail sit side by side on wide screens.
 */
export function MemoryPage() {
  const { t } = useTranslation()
  const { scope: routeScope, memoryId } = useParams()
  const [params] = useSearchParams()
  const desktop = useIsDesktop()
  const scope: MemoryScope = (routeScope ?? params.get('scope')) === 'user' ? 'user' : 'project'
  const backTo = `/memory${scope === 'user' ? '?scope=user' : ''}`

  if (!desktop && memoryId) {
    return (
      <div className="mx-auto w-full max-w-3xl px-4 pb-10 pt-3">
        <BackLink to={backTo} className="mb-3">
          {t('memory.back')}
        </BackLink>
        <MemoryDetail scope={scope} id={memoryId} />
      </div>
    )
  }

  return (
    <div className="flex h-full min-h-0">
      <MemoryList scope={scope} selected={memoryId} className={cn(desktop ? 'w-[24rem] shrink-0 border-r xl:w-[26rem]' : 'flex-1')} />
      {desktop && (
        <div className="relative min-w-0 flex-1 overflow-y-auto scrollbar-thin">
          <div className="mx-auto w-full max-w-4xl px-6 pb-10 pt-5">
            {memoryId ? (
              <MemoryDetail scope={scope} id={memoryId} />
            ) : (
              <EmptyState icon={<MousePointerClick />} title={t('memory.pick.title')} className="mt-16">
                {t('memory.pick.body')}
              </EmptyState>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

function MemoryList({ scope, selected, className }: { scope: MemoryScope; selected?: string; className?: string }) {
  const { t } = useTranslation()
  const [params, setParams] = useSearchParams()
  const [text, setText] = useState(params.get('q') ?? '')
  const [creating, setCreating] = useState(false)
  const writable = useFeature('memory_write')
  const project = useProject()
  const deferred = useDeferredValue(text.trim())
  const marker = (params.get('marker') as Marker | null) ?? 'all'
  const classification = (params.get('class') as MemoryClass | null) ?? undefined
  const tag = params.get('tag') ?? undefined
  const filter: MemoryFilter = {
    classification,
    tag,
    mandatory: marker === 'mandatory' ? true : undefined,
    important: marker === 'important' ? true : undefined,
  }
  const list = useMemories(scope, filter, deferred)
  const items = list.data?.items ?? []
  const filtered = !!deferred || marker !== 'all' || !!classification || !!tag

  const setParam = (key: string, value: string | null) => {
    const next = new URLSearchParams(params)
    if (value === null) next.delete(key)
    else next.set(key, value)
    setParams(next, { replace: true })
  }
  const clear = () => {
    setText('')
    setParams(scope === 'user' ? { scope: 'user' } : {}, { replace: true })
  }
  const query = params.toString() ? `?${params.toString()}` : ''

  return (
    <section aria-labelledby="memory-title" className={cn('flex min-h-0 flex-col bg-surface', className)}>
      <div className="grid gap-3 border-b px-4 pb-3 pt-5">
        <div className="flex items-center justify-between gap-3">
          <h1 id="memory-title" className="text-xl font-semibold tracking-tight">
            {t('memory.title')}
          </h1>
          {writable && (scope === 'user' || project) && (
            <Button size="sm" onClick={() => setCreating(true)}>
              <Plus />
              {t('memory.new')}
            </Button>
          )}
        </div>
        <Segmented aria-label={t('memory.scope')} value={scope} onValueChange={(v) => setParams(v === 'user' ? { scope: 'user' } : {}, { replace: true })} className="w-full">
          <SegmentedItem value="project" className="flex-1 justify-center">
            {t('memory.scopes.project')}
          </SegmentedItem>
          <SegmentedItem value="user" className="flex-1 justify-center">
            {t('memory.scopes.user')}
          </SegmentedItem>
        </Segmented>
        <div className="relative">
          <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-fg-subtle" />
          <Input type="search" value={text} onChange={(e) => setText(e.target.value)} placeholder={t('memory.search')} aria-label={t('memory.search')} className="pl-8" />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Segmented aria-label={t('memory.markers')} value={marker} onValueChange={(v) => setParam('marker', v === 'all' ? null : v)}>
            {(['all', 'mandatory', 'important'] as Marker[]).map((m) => (
              <SegmentedItem key={m} value={m}>
                {t(`memory.marker.${m}`)}
              </SegmentedItem>
            ))}
          </Segmented>
          <Select value={classification ?? 'any'} onValueChange={(v) => setParam('class', v === 'any' ? null : v)}>
            <SelectTrigger aria-label={t('memory.classification')} className="h-8 w-auto min-w-32 pointer-coarse:h-11">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="any">{t('memory.anyKind')}</SelectItem>
              {memoryClass.options.map((c) => (
                <SelectItem key={c} value={c}>
                  {t(`memory.class.${c}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {tag && (
            <Button size="sm" variant="soft" onClick={() => setParam('tag', null)} aria-label={t('memory.removeTag', { tag })}>
              #{tag}
              <X />
            </Button>
          )}
        </div>
      </div>

      <div className="relative min-h-0 flex-1 overflow-y-auto scrollbar-thin" aria-busy={list.isFetching}>
        {list.isPending ? (
          <ProjectGate when={scope === 'project'} compact>
            <SkeletonList rows={6} label={t('common.loading')} className="p-4" />
          </ProjectGate>
        ) : list.isError ? (
          <ErrorState className="m-4" message={errorMessage(list.error, t)} onRetry={() => void list.refetch()} retrying={list.isFetching} />
        ) : items.length === 0 ? (
          <EmptyState
            compact
            icon={<Brain />}
            title={filtered ? t('memory.empty.filtered') : t(`memory.empty.${scope}.title`)}
            action={
              filtered ? (
                <Button size="sm" onClick={clear}>
                  <X />
                  {t('memory.clearFilters')}
                </Button>
              ) : undefined
            }
          >
            {filtered ? null : t(`memory.empty.${scope}.body`)}
          </EmptyState>
        ) : (
          <ul className="divide-y" aria-label={t('memory.listLabel')}>
            {items.map((memory) => (
              <li key={memory.id}>
                <Link
                  to={`/memory/${scope}/${memory.id}${query}`}
                  aria-current={selected === memory.id ? 'page' : undefined}
                  className="grid gap-1.5 px-4 py-3 hover:bg-surface-2 focus-visible:-outline-offset-2 aria-[current=page]:bg-accent-soft/60"
                >
                  <span className="line-clamp-2 font-medium">{memory.title}</span>
                  <InlineMarkdown className="line-clamp-2 text-sm text-fg-muted">{memory.body}</InlineMarkdown>
                  <span className="flex flex-wrap items-center gap-2 text-sm text-fg-muted">
                    <MemoryBadges memory={memory} compact />
                    <RelativeTime value={memory.updated_at} className="ml-auto" />
                  </span>
                </Link>
              </li>
            ))}
          </ul>
        )}
      </div>
      {creating && <MemoryEditor scope={scope} open onOpenChange={setCreating} />}
    </section>
  )
}
