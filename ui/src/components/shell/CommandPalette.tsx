import { useDeferredValue, useState } from 'react'
import { useNavigate } from 'react-router'
import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { Dialog as DialogPrimitive } from 'radix-ui'
import { Brain, FileText, FolderGit2, ListChecks, MessageSquareText, Moon, Search, SearchCode, Sun } from 'lucide-react'
import { post } from '@/api/client'
import { useAnswers, useCapabilities, useDocHeads, useMemories, useSelection, useSessionHeads } from '@/api/queries'
import { astSearch } from '@/api/schemas'
import { visibleNav } from '@/app/nav'
import { usePalette } from '@/app/palette'
import { useProjectState } from '@/app/project'
import { Dialog, DialogContent } from '@/components/ui/dialog'
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandLoading,
} from '@/components/ui/command'
import { Kbd } from '@/components/ui/kbd'
import { useTheme } from '@/lib/theme'
import { answerPath } from '@/features/answers/paths'
import { symbolPath } from '@/features/code/paths'
import { SymbolIcon } from '@/features/code/SymbolIcon'
import { IndexBadge } from './IndexBadge'

const fold = (text: string) => text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase()

/**
 * Every typed word must appear in the item (accents ignored); items whose words start with the
 * search rank first. Stricter than cmdk's default fuzzy match, which lists too much.
 */
function filter(value: string, search: string, keywords?: string[]): number {
  const haystack = fold(`${value} ${keywords?.join(' ') ?? ''}`)
  const words = fold(search).split(/\s+/).filter(Boolean)
  if (words.length === 0) return 1
  if (!words.every((word) => haystack.includes(word))) return 0
  return words.every((word) => new RegExp(`(^|[\\s/_.:-])${word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`).test(haystack)) ? 1 : 0.5
}

/** Ctrl/Cmd+K: go to an area, switch project, search everything, or open a session, symbol, memory, Answer or doc page. */
export function CommandPalette() {
  const { t } = useTranslation()
  const { open, setOpen } = usePalette()
  const navigate = useNavigate()
  const [search, setSearch] = useState('')
  const deferred = useDeferredValue(search.trim())
  const caps = useCapabilities()
  const { projects, project, setProject } = useProjectState()
  const sessions = useSessionHeads()
  const selection = useSelection()
  const { resolved, setPreference } = useTheme()
  const docs = useDocHeads()
  const memories = useMemories('project', {}, deferred.length >= 2 ? deferred : '')
  const answers = useAnswers('user', deferred.length >= 2 ? deferred : '', open)

  // Quick text search over symbol names while the palette is open.
  const symbols = useQuery({
    queryKey: ['palette', 'symbols', selection, deferred],
    queryFn: ({ signal }) =>
      post('/api/ast/search', { selection, search: { query: deferred, mode: 'fts', k: 8, rerank: false } }, astSearch, signal),
    enabled: open && deferred.length >= 2 && !!selection,
    staleTime: 30_000,
  })

  const run = (action: () => void) => {
    setOpen(false)
    setSearch('')
    action()
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (!next) setSearch('')
      }}
    >
      <DialogContent side="top" hideClose className="overflow-hidden p-0" aria-describedby={undefined}>
        <DialogPrimitive.Title className="sr-only">{t('palette.title')}</DialogPrimitive.Title>
        <Command label={t('palette.title')} loop filter={filter}>
          <CommandInput value={search} onValueChange={setSearch} placeholder={t('palette.placeholder')} />
          <CommandList>
            <CommandEmpty>{t('palette.empty')}</CommandEmpty>

            <CommandGroup heading={t('palette.goTo')}>
              {visibleNav(caps.data).map((area) => (
                <CommandItem key={area.id} value={`go ${t(`nav.${area.id}`)} ${area.id}`} onSelect={() => run(() => navigate(area.path))}>
                  <area.icon />
                  {t(`nav.${area.id}`)}
                </CommandItem>
              ))}
            </CommandGroup>

            {/* Always offered for what was typed, whatever else matches. */}
            {search.trim().length >= 2 && (
              <CommandGroup forceMount>
                <CommandItem forceMount value="search everything" onSelect={() => run(() => navigate(`/search?q=${encodeURIComponent(search.trim())}`))}>
                  <Search />
                  {t('palette.searchAll', { query: search.trim() })}
                </CommandItem>
              </CommandGroup>
            )}

            {deferred.length >= 2 && (
              <CommandGroup heading={t('palette.symbols')}>
                {symbols.isFetching && <CommandLoading>{t('palette.searching')}</CommandLoading>}
                {symbols.data?.results.map((entity) => (
                  <CommandItem
                    key={entity.entity_key}
                    value={`symbol ${entity.entity_key}`}
                    keywords={[deferred]}
                    onSelect={() => run(() => navigate(symbolPath(entity.entity_key, deferred, entity.kind)))}
                  >
                    <SymbolIcon kind={entity.kind} />
                    <span className="font-mono">{entity.name}</span>
                    <span className="ml-auto min-w-0 truncate font-mono text-xs text-fg-muted">{entity.path}</span>
                  </CommandItem>
                ))}
                <CommandItem
                  value={`search code ${deferred}`}
                  keywords={[deferred]}
                  onSelect={() => run(() => navigate(`/code?q=${encodeURIComponent(deferred)}`))}
                >
                  <SearchCode />
                  {t('palette.searchCode', { query: deferred })}
                </CommandItem>
              </CommandGroup>
            )}

            {(sessions.data?.items.length ?? 0) > 0 && (
              <CommandGroup heading={t('palette.sessions')}>
                {sessions.data!.items.slice(0, 8).map((session) => (
                  <CommandItem
                    key={session.id}
                    value={`session ${session.title} ${session.id}`}
                    onSelect={() => run(() => navigate(`/work/sessions/${session.id}`))}
                  >
                    <ListChecks />
                    <span className="truncate">{session.title}</span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}

            {(memories.data?.items.length ?? 0) > 0 && (
              <CommandGroup heading={t('palette.memories')}>
                {memories.data!.items.slice(0, 6).map((memory) => (
                  <CommandItem
                    key={memory.id}
                    value={`memory ${memory.title} ${memory.id}`}
                    keywords={deferred ? [deferred] : undefined}
                    onSelect={() => run(() => navigate(`/memory/project/${memory.id}`))}
                  >
                    <Brain />
                    <span className="truncate">{memory.title}</span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}

            {(answers.data?.items.length ?? 0) > 0 && (
              <CommandGroup heading={t('palette.answers')}>
                {answers.data!.items.slice(0, 6).map((answer) => (
                  <CommandItem
                    key={answer.id}
                    value={`answer ${answer.title} ${answer.id}`}
                    keywords={deferred ? [deferred] : undefined}
                    onSelect={() => run(() => navigate(answerPath('user', answer.id)))}
                  >
                    <MessageSquareText />
                    <span className="truncate">{answer.title}</span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}

            {(docs.data?.heads.length ?? 0) > 0 && (
              <CommandGroup heading={t('palette.docs')}>
                {docs.data!.heads.slice(0, deferred ? 200 : 6).map((head) => (
                  <CommandItem key={head.slug} value={`doc ${head.title} ${head.source_path ?? ''}`} onSelect={() => run(() => navigate(`/docs/${encodeURIComponent(head.slug)}`))}>
                    <FileText />
                    <span className="truncate">{head.title}</span>
                    {head.source_path && <span className="ml-auto min-w-0 truncate font-mono text-xs text-fg-muted">{head.source_path}</span>}
                  </CommandItem>
                ))}
              </CommandGroup>
            )}

            <CommandGroup heading={t('palette.projects')}>
              {projects
                .filter((p) => p.id !== project?.id)
                .map((p) => (
                  <CommandItem key={p.id} value={`project ${p.name} ${p.version ?? ''}`} onSelect={() => run(() => setProject(p.id))}>
                    <FolderGit2 />
                    <span className="truncate">{t('palette.switchTo', { name: p.name })}</span>
                    <span className="ml-auto">
                      <IndexBadge state={p.index_state} />
                    </span>
                  </CommandItem>
                ))}
            </CommandGroup>

            <CommandGroup heading={t('palette.preferences')}>
              <CommandItem
                value="theme toggle dark light"
                onSelect={() => run(() => setPreference(resolved === 'dark' ? 'light' : 'dark'))}
              >
                {resolved === 'dark' ? <Sun /> : <Moon />}
                {resolved === 'dark' ? t('palette.lightTheme') : t('palette.darkTheme')}
              </CommandItem>
            </CommandGroup>
          </CommandList>
          <div className="hidden items-center gap-4 border-t px-3 py-2 text-xs text-fg-muted sm:flex">
            <span className="flex items-center gap-1">
              <Kbd>↑</Kbd>
              <Kbd>↓</Kbd> {t('palette.hintMove')}
            </span>
            <span className="flex items-center gap-1">
              <Kbd>↵</Kbd> {t('palette.hintOpen')}
            </span>
            <span className="flex items-center gap-1">
              <Kbd>Esc</Kbd> {t('palette.hintClose')}
            </span>
          </div>
        </Command>
      </DialogContent>
    </Dialog>
  )
}
