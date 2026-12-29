import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Check, ChevronsUpDown, FolderGit2, GitBranch } from 'lucide-react'
import { useProjectState } from '@/app/project'
import type { Project } from '@/api/schemas'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { Skeleton } from '@/components/ui/skeleton'
import { cn } from '@/lib/utils'
import { IndexBadge } from './IndexBadge'
import { NoProject } from './ProjectGate'

/** The single project context control in the header. */
export function ProjectSwitcher({ compact = false }: { compact?: boolean }) {
  const { t } = useTranslation()
  const { project, projects, loading, error, retry, setProject } = useProjectState()
  const [open, setOpen] = useState(false)

  if (loading) return <Skeleton className="h-8 w-40" />
  if (error) {
    return (
      <button type="button" onClick={retry} className="rounded-md px-2 py-1 text-sm text-danger hover:bg-danger-soft">
        {t('project.loadFailed')}
      </button>
    )
  }

  if (!project) {
    return (
      <Popover>
        <PopoverTrigger className="flex h-8 min-w-0 items-center gap-2 rounded-md px-2 text-sm text-fg-muted hover:bg-surface-2 aria-expanded:bg-surface-2 pointer-coarse:h-11">
          <FolderGit2 aria-hidden className="size-4 shrink-0" />
          <span className="truncate">{t('project.empty.title')}</span>
        </PopoverTrigger>
        <PopoverContent className="w-[22rem] p-0" align="start">
          <NoProject compact />
        </PopoverContent>
      </Popover>
    )
  }

  const choose = (p: Project) => {
    setProject(p.id)
    setOpen(false)
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger
        aria-label={t('project.switch', { name: project.name })}
        className={cn(
          'flex h-8 min-w-0 items-center gap-2 rounded-md px-2 text-left hover:bg-surface-2 aria-expanded:bg-surface-2 pointer-coarse:h-11',
          compact ? 'max-w-[11rem]' : 'max-w-xs',
        )}
      >
        <FolderGit2 aria-hidden className="size-4 shrink-0 text-fg-muted" />
        <span className="truncate font-semibold">{project.name}</span>
        {project.version && !compact && (
          <span className="hidden min-w-0 items-center gap-1 truncate font-mono text-xs text-fg-muted sm:inline-flex">
            <GitBranch aria-hidden className="size-3 shrink-0" />
            <span className="truncate">{project.version}</span>
          </span>
        )}
        <ChevronsUpDown aria-hidden className="size-3.5 shrink-0 text-fg-muted" />
      </PopoverTrigger>
      <PopoverContent className="w-[22rem] p-0" align="start">
        <Command>
          <CommandInput placeholder={t('project.search')} aria-label={t('project.search')} />
          <CommandList>
            <CommandEmpty>{t('project.none')}</CommandEmpty>
            <CommandGroup heading={t('project.heading')}>
              {projects.map((p) => (
                <CommandItem
                  key={p.id}
                  value={`${p.name} ${p.version ?? ''} ${p.dir ?? ''}`}
                  onSelect={() => choose(p)}
                  className="items-start"
                >
                  <Check aria-hidden className={cn('mt-0.5', p.id === project.id ? '!text-accent' : 'invisible')} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="truncate font-medium">{p.name}</span>
                      <IndexBadge state={p.index_state} />
                    </div>
                    <div className="mt-0.5 flex min-w-0 items-center gap-2 font-mono text-xs text-fg-muted">
                      {p.version && <span className="shrink-0">{p.version}</span>}
                      <span className="truncate">{p.dir ?? t('project.noCheckout')}</span>
                    </div>
                  </div>
                </CommandItem>
              ))}
            </CommandGroup>
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  )
}
