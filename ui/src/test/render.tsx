import type { ReactElement } from 'react'
import { render } from '@testing-library/react'
import { createMemoryRouter, RouterProvider } from 'react-router'
import { createQueryClient, Providers } from '@/app/providers'
import { routes } from '@/app/router'

/** Renders the whole app (providers + routes) at a path, against the MSW mock daemon. */
export function renderApp(path = '/now') {
  const client = createQueryClient()
  client.setDefaultOptions({ queries: { ...client.getDefaultOptions().queries, retry: false } })
  const router = createMemoryRouter(routes, { initialEntries: [path] })
  const result = render(
    <Providers client={client}>
      <RouterProvider router={router} />
    </Providers>,
  )
  return { ...result, router }
}

export function renderWithProviders(ui: ReactElement) {
  const client = createQueryClient()
  return render(<Providers client={client}>{ui}</Providers>)
}
