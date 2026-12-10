import type { ReactNode } from 'react'
import { describe, expect, it } from 'vitest'
import { renderHook, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { useMeshGraph, useMeshImpact, useMeshSystem } from '@/api/mesh'
import { createQueryClient } from '@/app/providers'
import { SYSTEM } from '@/mocks/fixtures/mesh'
import { server } from '@/mocks/node'
import { renderApp } from '@/test/render'

/** Records the mesh URLs the UI asks for. */
function spy() {
  const urls: URL[] = []
  server.events.on('request:start', ({ request }) => {
    const url = new URL(request.url)
    if (url.pathname.startsWith('/api/mesh')) urls.push(url)
  })
  return urls
}

const graphLabel = () => screen.findByRole('img', { name: /^Mesh graph:/ })

async function openSystem(user: ReturnType<typeof userEvent.setup>, text: string, option: string | RegExp) {
  await user.type(await screen.findByRole('combobox', { name: 'Find a system' }), text)
  await user.click(await screen.findByRole('option', { name: option }))
}

describe('Mesh page', () => {
  it('is in the navigation and draws every system and relation', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/now')
    const nav = screen.getAllByRole('navigation', { name: 'Main' })[0]!
    await user.click(await within(nav).findByRole('link', { name: 'Mesh' }))
    await waitFor(() => expect(router.state.location.pathname).toBe('/mesh'))
    expect(await screen.findByRole('heading', { level: 1, name: 'Mesh' })).toBeInTheDocument()
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 10 systems, 20 relations')
    expect(screen.getByText("This machine's projects")).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Legend' }))
    const legend = await screen.findByRole('dialog', { name: 'Legend' })
    expect(within(legend).getByText('Drift')).toBeInTheDocument()
    expect(within(legend).getByText(/no longer offers it/)).toBeInTheDocument()
  })

  it('filters relations by kind and status without losing systems', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/mesh')
    await graphLabel()
    await user.click(within(screen.getByRole('group', { name: 'Kinds' })).getByRole('button', { name: 'gRPC' }))
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 10 systems, 2 relations')
    await user.click(within(screen.getByRole('group', { name: 'Statuses' })).getByRole('button', { name: 'Drift' }))
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 10 systems, 1 relations')
    expect(router.state.location.search).toBe('?kinds=grpc&statuses=drift')
    await user.click(screen.getByRole('button', { name: 'Clear filters' }))
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 10 systems, 20 relations')
  })

  it('shows every version on request', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    expect(urls.at(-1)?.searchParams.get('version')).toBe('default')
    await user.click(screen.getByRole('radio', { name: 'All versions' }))
    // Still one node per system; the other versions' edges join the graph.
    await waitFor(() => expect(screen.getByRole('img', { name: /^Mesh graph:/ })).toHaveAccessibleName('Mesh graph: 10 systems, 23 relations'))
    expect(urls.at(-1)?.searchParams.get('version')).toBe('all')
    const issues = screen.getByRole('list', { name: 'Issues' })
    const release = within(issues).getByRole('button', { name: /orders@release\/1 → inventory@main/ })
    await user.click(release)
    const relation = await screen.findByRole('region', { name: 'inventory.Stock/Reserve' })
    expect(within(relation).getByRole('button', { name: 'orders@release/1' })).toBeInTheDocument()
    expect(within(relation).getByRole('button', { name: 'inventory@main' })).toBeInTheDocument()
  })

  it('opens a found system: what it provides and consumes, its edges and evidence, per version', async () => {
    const user = userEvent.setup()
    const urls = spy()
    const { router } = renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'orders-svc', 'orders main')
    const panel = await screen.findByRole('region', { name: 'orders' })
    expect(router.state.location.search).toContain(`system=${SYSTEM.orders}`)
    const http = await within(panel).findByRole('list', { name: 'HTTP' })
    expect(within(http).getByText('GET /orders/{}/items')).toBeInTheDocument()
    expect(within(http).getAllByText('Extracted')).not.toHaveLength(0)
    expect(within(panel).getByRole('list', { name: 'Databases' })).toHaveTextContent('Medium confidence')

    await user.click(within(panel).getByRole('tab', { name: /Consumes/ }))
    const consumes = within(panel).getByRole('list', { name: 'Consumes' })
    expect(within(consumes).getByRole('button', { name: /inventory\.Stock\/Reserve/ })).toHaveTextContent(/Drift.*to inventory/)

    await user.click(within(panel).getByRole('tab', { name: /Edges/ }))
    expect(within(within(panel).getByRole('list', { name: 'Inbound' })).getAllByRole('button', { name: /from edge-gateway/ })).toHaveLength(3)
    expect(within(panel).getByRole('list', { name: 'Inbound' })).toHaveTextContent('from restricted system')

    await user.click(within(panel).getByRole('tab', { name: /Evidence/ }))
    expect(within(within(panel).getByRole('list', { name: 'Evidence' })).getByText('src/http/orders.rs:42')).toBeInTheDocument()

    // Two versions: the selector reads the other one.
    await user.click(within(panel).getByRole('combobox', { name: 'Version' }))
    await user.click(await screen.findByRole('option', { name: 'release/1' }))
    await waitFor(() => expect(urls.some((u) => u.pathname === '/api/mesh/system' && u.searchParams.get('version') === 'release/1')).toBe(true))
    await user.click(within(panel).getByRole('tab', { name: /Provides/ }))
    await waitFor(() => expect(within(panel).getByRole('list', { name: 'HTTP' })).not.toHaveTextContent('GET /orders/{}/items'))
    expect(router.state.location.search).toContain('version=release%2F1')
  })

  it('runs the impact of an interface and lists the reached systems by depth', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'billing', /^billing/)
    const panel = await screen.findByRole('region', { name: 'billing' })
    await user.click(await within(panel).findByRole('button', { name: 'Impact of billing.v1.Billing/Charge' }))
    const impact = await screen.findByRole('region', { name: 'Impact' })
    const direct = await within(impact).findByRole('list', { name: 'Direct consumers' })
    expect(within(direct).getAllByRole('button').map((b) => b.textContent)).toEqual(['orders'])
    const second = within(impact).getByRole('list', { name: '2 steps away' })
    expect(second).toHaveTextContent('edge-gateway')
    expect(second).toHaveTextContent('restricted system')
    expect(second).toHaveTextContent('via orders')
    const sent = urls.find((u) => u.pathname === '/api/mesh/impact')!
    expect(Object.fromEntries(sent.searchParams)).toEqual({ project: SYSTEM.billing, version: 'main', kind: 'grpc', identity: 'billing.v1.Billing/Charge', depth: '3' })

    // A reached system opens without losing the impact.
    await user.click(within(second).getByRole('button', { name: /edge-gateway/ }))
    expect(await screen.findByRole('region', { name: 'edge-gateway' })).toBeInTheDocument()
    expect(screen.getByRole('region', { name: 'Impact' })).toBeInTheDocument()
    await user.click(within(impact).getByRole('button', { name: 'Clear impact' }))
    expect(screen.queryByRole('region', { name: 'Impact' })).not.toBeInTheDocument()
  })

  it('shows a restricted system without asking for its document', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'restricted', 'restricted system')
    const panel = await screen.findByRole('region', { name: 'restricted system' })
    expect(panel).toHaveTextContent("Your grants don't cover this system")
    expect(within(panel).getByRole('list', { name: 'Outbound' })).toHaveTextContent('to orders')
    expect(urls.some((u) => u.pathname === '/api/mesh/system')).toBe(false)
  })

  it('lists the issues, filters them and focuses a relation', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/mesh')
    await graphLabel()
    const issues = screen.getByRole('list', { name: 'Issues' })
    expect(within(issues).getAllByRole('button')).toHaveLength(5)
    await user.click(screen.getByRole('radio', { name: /^Drift/ }))
    expect(within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')).toHaveLength(2)
    await user.click(screen.getByRole('radio', { name: /^Unresolved/ }))
    const unresolved = within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')
    expect(unresolved.map((b) => b.textContent)).toEqual([expect.stringContaining('rabbitmq:payments.settled'), expect.stringContaining('mailer')])

    await user.click(unresolved[1]!)
    const relation = await screen.findByRole('region', { name: 'POST /send' })
    expect(relation).toHaveTextContent('Unresolved')
    expect(relation).toHaveTextContent('Declared')
    expect(within(relation).getByRole('list', { name: 'Evidence' })).toHaveTextContent('.graphit/mesh.yaml:6')
    expect(router.state.location.search).toBe('?edge=e13')
    expect(unresolved[1]).toHaveAttribute('aria-current', 'true')

    // From the relation to its consumer.
    await user.click(within(relation).getByRole('button', { name: 'notifications@main' }))
    expect(await screen.findByRole('region', { name: 'notifications' })).toBeInTheDocument()
  })

  it('opens an ambiguous relation with its candidates from a link', async () => {
    renderApp('/mesh?edge=e03')
    const relation = await screen.findByRole('region', { name: 'GET /health' })
    expect(within(relation).getByRole('list', { name: 'Candidates' })).toHaveTextContent(/orders.*billing.*inventory/)
  })

  it('explains an empty mesh and how to declare relations', async () => {
    localStorage.setItem('graphit.mock.scenario', 'empty')
    renderApp('/mesh')
    expect(await screen.findByText('No systems in the mesh yet')).toBeInTheDocument()
    expect(screen.getByText(/fills in as projects are indexed/)).toBeInTheDocument()
    expect(screen.getByText('.graphit/mesh.yaml')).toBeInTheDocument()
    expect(screen.queryByRole('img', { name: /^Mesh graph:/ })).not.toBeInTheDocument()
  })

  it('shows a failure with a retry', async () => {
    server.use(http.get('/api/mesh', () => HttpResponse.json({ error: { code: 'mesh_unavailable' } }, { status: 503 })))
    renderApp('/mesh')
    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent("The mesh can't be read right now")
    expect(within(alert).getByRole('button', { name: 'Retry' })).toBeInTheDocument()
  })

  it('explains a request the daemon rejects', async () => {
    const user = userEvent.setup()
    server.use(http.get('/api/mesh/impact', () => HttpResponse.json({ error: { code: 'invalid_arguments', message: 'unknown kind' } }, { status: 400 })))
    renderApp(`/mesh?system=${SYSTEM.billing}`)
    const panel = await screen.findByRole('region', { name: 'billing' })
    await user.click(await within(panel).findByRole('button', { name: 'Impact of POST /invoices' }))
    const impact = await screen.findByRole('region', { name: 'Impact' })
    expect(await within(impact).findByRole('alert')).toHaveTextContent('The daemon rejected this request.')
    // The graph and the panel stay usable.
    expect(screen.getByRole('img', { name: /^Mesh graph:/ })).toBeInTheDocument()
    expect(within(panel).getByRole('list', { name: 'HTTP' })).toBeInTheDocument()
  })

  it('says when a system left the mesh', async () => {
    server.use(http.get('/api/mesh/system', () => HttpResponse.json({ error: { code: 'mesh_system_not_found' } }, { status: 404 })))
    renderApp(`/mesh?system=${SYSTEM.inventory}&version=main`)
    const panel = await screen.findByRole('region', { name: 'inventory' })
    expect(await within(panel).findByRole('alert')).toHaveTextContent('This system is no longer in the mesh')
  })
})

describe('mesh hooks', () => {
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={createQueryClient()}>{children}</QueryClientProvider>

  it('read the graph with its version mode and kind', async () => {
    const urls = spy()
    const { result } = renderHook(() => useMeshGraph('all', 'grpc'), { wrapper })
    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(urls.at(-1)?.search).toBe('?version=all&kind=grpc')
    expect(result.current.data?.edges.every((e) => e.kind === 'grpc')).toBe(true)
  })

  it('read a system at a version and wait for a project', async () => {
    const urls = spy()
    const idle = renderHook(() => useMeshSystem(undefined, undefined), { wrapper })
    expect(idle.result.current.fetchStatus).toBe('idle')
    const { result } = renderHook(() => useMeshSystem(SYSTEM.orders, 'release/1'), { wrapper })
    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(result.current.data?.outbound.map((e) => e.id)).toEqual(['e21', 'e22'])
    expect(urls.filter((u) => u.pathname === '/api/mesh/system')).toHaveLength(1)
  })

  it('read the impact of an interface at the default depth', async () => {
    const urls = spy()
    const { result } = renderHook(() => useMeshImpact({ project: SYSTEM.orders, version: 'main', kind: 'http', identity: 'GET /orders/{}' }), { wrapper })
    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(urls.at(-1)?.searchParams.get('depth')).toBe('3')
    expect(result.current.data?.origin).toEqual({ system: SYSTEM.orders, version: 'main' })
    expect(result.current.data?.systems.map((s) => [s.system.name, s.depth])).toEqual([
      ['edge-gateway', 1],
      [null, 1],
      // analytics reads the restricted system.
      ['analytics', 2],
    ])
  })
})
