import { NavLink } from 'react-router'
import { useTranslation } from 'react-i18next'
import { PanelLeftClose, PanelLeftOpen } from 'lucide-react'
import { useCapabilities } from '@/api/queries'
import { visibleNav } from '@/app/nav'
import { Tooltip } from '@/components/ui/tooltip'
import { Skeleton } from '@/components/ui/skeleton'
import { cn } from '@/lib/utils'
import { Logo } from './Logo'

/**
 * Left navigation. Expanded with labels on desktop, icons only when collapsed or on tablets
 * (the parent passes `collapsed`). Hidden on phones, where the bottom tab bar takes over.
 */
export function NavRail({
  collapsed,
  canToggle,
  onToggle,
}: {
  collapsed: boolean
  canToggle: boolean
  onToggle: () => void
}) {
  const { t } = useTranslation()
  const caps = useCapabilities()
  const areas = visibleNav(caps.data)

  return (
    <nav
      aria-label={t('nav.label')}
      className={cn(
        'hidden shrink-0 flex-col border-r bg-surface md:flex',
        'transition-[width] duration-150 ease-out',
        collapsed ? 'w-14' : 'w-56',
      )}
    >
      <div className={cn('flex h-12 items-center gap-2 border-b', collapsed ? 'justify-center' : 'px-4')}>
        <Logo className="size-6" />
        {!collapsed && <span className="text-md font-semibold tracking-tight">Graphit</span>}
      </div>
      <ul className="flex flex-1 flex-col gap-0.5 overflow-y-auto p-2 scrollbar-thin">
        {caps.isPending
          ? Array.from({ length: 6 }, (_, i) => (
              <li key={i} className="px-2 py-2">
                <Skeleton className="h-4" />
              </li>
            ))
          : areas.map((area) => (
              <li key={area.id}>
                <Tooltip content={t(`nav.${area.id}`)} side="right" disabled={!collapsed}>
                  <NavLink
                    to={area.path}
                    aria-label={collapsed ? t(`nav.${area.id}`) : undefined}
                    className={({ isActive }) =>
                      cn(
                        'group flex h-9 items-center gap-3 rounded-md text-base font-medium text-fg-muted transition-colors',
                        'hover:bg-surface-2 hover:text-fg',
                        collapsed ? 'justify-center' : 'px-2.5',
                        isActive && 'bg-accent-soft text-accent-soft-fg hover:bg-accent-soft hover:text-accent-soft-fg',
                      )
                    }
                  >
                    <area.icon aria-hidden className="size-[18px] shrink-0" />
                    {!collapsed && <span className="truncate">{t(`nav.${area.id}`)}</span>}
                  </NavLink>
                </Tooltip>
              </li>
            ))}
      </ul>
      {canToggle && (
        <div className="border-t p-2">
          <Tooltip content={collapsed ? t('nav.expand') : t('nav.collapse')} side="right">
            <button
              type="button"
              onClick={onToggle}
              aria-label={collapsed ? t('nav.expand') : t('nav.collapse')}
              aria-expanded={!collapsed}
              className={cn(
                'flex h-9 w-full items-center gap-3 rounded-md text-sm text-fg-muted hover:bg-surface-2 hover:text-fg',
                collapsed ? 'justify-center' : 'px-2.5',
              )}
            >
              {collapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
              {!collapsed && <span>{t('nav.collapse')}</span>}
            </button>
          </Tooltip>
        </div>
      )}
    </nav>
  )
}
