import { createBrowserRouter, Navigate, type RouteObject } from 'react-router'
import { AppShell } from '@/components/shell/AppShell'
import { ComingSoon } from '@/features/ComingSoon'
import { NotFound, RouteError } from '@/features/RouteError'
import { NowPage } from '@/features/now/NowPage'
import { WorkPage } from '@/features/work/WorkPage'
import { CodePage } from '@/features/code/CodePage'
import { CapabilityGate } from './CapabilityGate'

export const routes: RouteObject[] = [
  {
    element: <AppShell />,
    errorElement: <RouteError />,
    children: [
      { index: true, element: <Navigate to="/now" replace /> },
      { path: 'now', element: <NowPage /> },
      { path: 'work', element: <WorkPage /> },
      { path: 'work/sessions/:sessionId', element: <WorkPage /> },
      { path: 'work/tasks/:taskId', element: <WorkPage /> },
      { path: 'code', element: <CodePage /> },
      { path: 'code/symbol/:entityKey', element: <CodePage /> },
      { path: 'memory', element: <ComingSoon area="memory" /> },
      { path: 'docs', element: <ComingSoon area="docs" /> },
      {
        path: 'hub',
        element: (
          <CapabilityGate feature="hub">
            <ComingSoon area="hub" />
          </CapabilityGate>
        ),
      },
      { path: 'status', element: <ComingSoon area="status" /> },
      { path: '*', element: <NotFound /> },
    ],
  },
]

export const createRouter = () => createBrowserRouter(routes)
