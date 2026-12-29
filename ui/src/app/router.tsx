import type { ReactElement } from 'react'
import { createBrowserRouter, Navigate, type RouteObject } from 'react-router'
import { AppShell } from '@/components/shell/AppShell'
import { NotFound, RouteError } from '@/features/RouteError'
import { NowPage } from '@/features/now/NowPage'
import { WorkPage } from '@/features/work/WorkPage'
import { CodePage } from '@/features/code/CodePage'
import { MeshPage } from '@/features/mesh/MeshPage'
import { MemoryPage } from '@/features/memory/MemoryPage'
import { DocsPage } from '@/features/docs/DocsPage'
import { HubPage } from '@/features/hub/HubPage'
import { StatusPage } from '@/features/status/StatusPage'
import { LivePage } from '@/features/live/LivePage'
import { AnswersPage } from '@/features/answers/AnswersPage'
import { SearchPage } from '@/features/search/SearchPage'
import { ProjectGate } from '@/components/shell/ProjectGate'
import { CapabilityGate } from './CapabilityGate'
import type { NavArea } from './nav'

/** Areas that show nothing without a project. */
const gated = (page: NavArea['id'], element: ReactElement) => <ProjectGate page={page}>{element}</ProjectGate>

// The daemon serves the page for exactly these paths (crates/graphit-app/src/foreground_ui.rs).
export const routes: RouteObject[] = [
  {
    element: <AppShell />,
    errorElement: <RouteError />,
    children: [
      { index: true, element: <Navigate to="/now" replace /> },
      { path: 'now', element: gated('now', <NowPage />) },
      { path: 'work', element: gated('work', <WorkPage />) },
      { path: 'work/sessions/:sessionId', element: gated('work', <WorkPage />) },
      { path: 'work/tasks/:taskId', element: gated('work', <WorkPage />) },
      { path: 'code', element: gated('code', <CodePage />) },
      { path: 'code/symbol/:entityKey', element: gated('code', <CodePage />) },
      { path: 'mesh', element: <MeshPage /> },
      { path: 'memory', element: <MemoryPage /> },
      { path: 'memory/:scope/:memoryId', element: <MemoryPage /> },
      ...['answers', 'answers/:scope/:answerId'].map((path) => ({
        path,
        element: (
          <CapabilityGate feature="answers">
            <AnswersPage />
          </CapabilityGate>
        ),
      })),
      { path: 'search', element: gated('search', <SearchPage />) },
      { path: 'docs', element: gated('docs', <DocsPage />) },
      { path: 'docs/:slug', element: gated('docs', <DocsPage />) },
      ...['hub', 'hub/:section'].map((path) => ({
        path,
        element: (
          <CapabilityGate feature="hub">
            <HubPage />
          </CapabilityGate>
        ),
      })),
      ...['live', 'live/:sessionId'].map((path) => ({
        path,
        element: (
          <CapabilityGate feature="live" agent>
            <LivePage />
          </CapabilityGate>
        ),
      })),
      { path: 'status', element: <StatusPage /> },
      { path: '*', element: <NotFound /> },
    ],
  },
]

export const createRouter = () => createBrowserRouter(routes)
