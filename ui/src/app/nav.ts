import { Activity, BookOpen, Boxes, Braces, Brain, Gauge, ListChecks, MessageSquareText, MessagesSquare, Network, Search, type LucideIcon } from 'lucide-react'
import type { Capabilities } from '@/api/schemas'

export type NavArea = {
  id: 'now' | 'search' | 'work' | 'code' | 'mesh' | 'memory' | 'answers' | 'docs' | 'live' | 'hub' | 'status'
  path: string
  icon: LucideIcon
  /** Shown in the phone tab bar; the rest go to the "More" sheet. */
  primary: boolean
  available?: (caps: Capabilities) => boolean
}

export const NAV: NavArea[] = [
  { id: 'now', path: '/now', icon: Activity, primary: true },
  { id: 'work', path: '/work', icon: ListChecks, primary: true },
  { id: 'code', path: '/code', icon: Braces, primary: true },
  { id: 'memory', path: '/memory', icon: Brain, primary: true },
  // Like Code, every deployment has it: the daemon resolves a local mesh without a Broker.
  { id: 'mesh', path: '/mesh', icon: Network, primary: false },
  { id: 'search', path: '/search', icon: Search, primary: false },
  { id: 'answers', path: '/answers', icon: MessageSquareText, primary: false, available: (caps) => caps.features.answers },
  { id: 'docs', path: '/docs', icon: BookOpen, primary: false },
  // Shown when the default agent cannot run it too: the page then says why.
  { id: 'live', path: '/live', icon: MessagesSquare, primary: false, available: (caps) => caps.features.live || !caps.agent.available },
  { id: 'hub', path: '/hub', icon: Boxes, primary: false, available: (caps) => caps.features.hub },
  { id: 'status', path: '/status', icon: Gauge, primary: false },
]

export function visibleNav(caps: Capabilities | undefined): NavArea[] {
  return NAV.filter((area) => !area.available || (caps ? area.available(caps) : false))
}
