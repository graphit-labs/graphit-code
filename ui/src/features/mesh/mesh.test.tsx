import type { ReactNode } from 'react'
import { describe, expect, it } from 'vitest'
import { renderHook, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { useMeshGraph, useMeshImpact, useMeshOutage, useMeshSystem } from '@/api/mesh'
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
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 14 systems, 24 relations')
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
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 14 systems, 24 relations')
  })

  it('shows every version on request', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    expect(urls.at(-1)?.searchParams.get('version')).toBe('default')
    await user.click(screen.getByRole('radio', { name: 'All versions' }))
    // Still one node per system; the other versions' edges join the graph.
    await waitFor(() => expect(screen.getByRole('img', { name: /^Mesh graph:/ })).toHaveAccessibleName('Mesh graph: 14 systems, 27 relations'))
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

describe('Mesh resources and what-ifs', () => {
  it('opens a resource from the graph alone: engine, owner, who uses it and where', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'postgres', /postgres:\/\/orders-db/)
    const panel = await screen.findByRole('region', { name: 'postgres://orders-db' })
    expect(panel).toHaveTextContent('Resource')
    expect(panel).toHaveTextContent('postgres')
    const consumers = within(panel).getByRole('list', { name: 'Used by' })
    expect(within(consumers).getByRole('button', { name: 'orders' })).toBeInTheDocument()
    expect(within(consumers).getByRole('button', { name: 'billing' })).toBeInTheDocument()
    expect(consumers).toHaveTextContent('postgres://orders-db/orders')
    expect(consumers).toHaveTextContent('src/db.rs:12')
    expect(urls.some((u) => u.pathname === '/api/mesh/system')).toBe(false)

    // The owner opens the owning system.
    await user.click(within(panel).getAllByRole('button', { name: 'orders' })[0]!)
    expect(await screen.findByRole('region', { name: 'orders' })).toBeInTheDocument()
  })

  it('shows what goes down or degrades when a resource fails, by effect and depth', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp(`/mesh?system=${encodeURIComponent(SYSTEM.ordersDb)}`)
    const panel = await screen.findByRole('region', { name: 'postgres://orders-db' })
    await user.click(within(panel).getByRole('button', { name: 'What if it goes down?' }))
    const outage = await screen.findByRole('region', { name: 'What if it goes down?' })
    expect(await within(outage).findByRole('status')).toHaveTextContent('5 down · 1 degraded')
    expect(within(within(outage).getByRole('list', { name: 'Down, Direct consumers' })).getAllByRole('button').map((b) => b.textContent)).toEqual(['orders', 'billing'])
    const second = within(outage).getByRole('list', { name: 'Down, 2 steps away' })
    expect(second).toHaveTextContent('edge-gateway')
    expect(second).toHaveTextContent('via orders')
    expect(within(outage).getByRole('list', { name: 'Degraded, 2 steps away' })).toHaveTextContent('notifications')
    const sent = urls.find((u) => u.pathname === '/api/mesh/outage')!
    expect(Object.fromEntries(sent.searchParams)).toEqual({ project: SYSTEM.ordersDb, depth: '6' })

    // A shallower walk.
    await user.click(within(outage).getByRole('combobox', { name: 'Depth' }))
    await user.click(await screen.findByRole('option', { name: '1' }))
    await waitFor(() => expect(within(outage).getByRole('status')).toHaveTextContent('2 down · 0 degraded'))
    expect(urls.at(-1)?.searchParams.get('depth')).toBe('1')

    // A reached system opens without losing the outage; clearing it ends the overlay.
    await user.click(within(outage).getByRole('button', { name: 'billing' }))
    expect(await screen.findByRole('region', { name: 'billing' })).toBeInTheDocument()
    expect(screen.getByRole('region', { name: 'What if it goes down?' })).toBeInTheDocument()
    await user.click(within(outage).getByRole('button', { name: 'Clear outage' }))
    expect(screen.queryByRole('region', { name: 'What if it goes down?' })).not.toBeInTheDocument()
  })

  it('lists the contracts others use and shows where each consumer uses a changed one', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const panel = await screen.findByRole('region', { name: 'orders' })
    const http = await within(panel).findByRole('list', { name: 'HTTP in use' })
    expect(http).toHaveTextContent('Used by 2 systems: edge-gateway, restricted system')
    await user.click(within(http).getByRole('button', { name: 'What if GET /orders/{} changes?' }))
    const impact = await screen.findByRole('region', { name: 'Impact' })
    const direct = await within(impact).findByRole('list', { name: 'Direct consumers' })
    expect(within(direct).getByRole('list', { name: 'Where edge-gateway uses it' })).toHaveTextContent('src/proxy/orders.ts:12')
    expect(urls.at(-1)?.searchParams.get('identity')).toBe('GET /orders/{}')

    // Every interface of a kind at once.
    await user.click(within(panel).getByRole('button', { name: 'Every HTTP interface' }))
    await waitFor(() => expect(urls.at(-1)?.pathname).toBe('/api/mesh/impact'))
    expect(urls.at(-1)?.searchParams.has('identity')).toBe(false)
    expect(within(impact).getByText('Every HTTP interface')).toBeInTheDocument()

    // An outage replaces the impact overlay.
    await user.click(within(panel).getByRole('button', { name: 'What if it goes down?' }))
    expect(await screen.findByRole('region', { name: 'What if it goes down?' })).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Impact' })).not.toBeInTheDocument()
  })
})

describe('Mesh declarations', () => {
  const declarationsOf = async (panel: HTMLElement) => within(panel).findByRole('region', { name: /^Declarations/ })

  it('lists, deletes and adds a project\'s declarations', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const panel = await screen.findByRole('region', { name: 'orders' })
    const section = await declarationsOf(panel)
    expect(await within(section).findByRole('list', { name: 'Aliases' })).toHaveTextContent('orders.internal')
    const provided = within(section).getByRole('list', { name: 'Provided' })
    expect(provided).toHaveTextContent('kafka:orders.created')
    expect(provided).toHaveTextContent('Declared')
    expect(within(section).getByRole('list', { name: 'Ignored' })).toHaveTextContent('sql:tmp_*')
    expect(urls.find((u) => u.pathname === '/api/mesh/declarations')?.searchParams.get('version')).toBe('main')

    // Delete asks first.
    await user.click(within(section).getByRole('button', { name: 'Delete orders.internal' }))
    const confirm = await screen.findByRole('alertdialog', { name: 'Delete this declaration?' })
    expect(confirm).toHaveTextContent('Removes orders.internal from .graphit/mesh.yaml in orders')
    await user.click(within(confirm).getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(within(section).getByRole('list', { name: 'Aliases' })).not.toHaveTextContent('orders.internal'))

    // Add: a resource this system uses, with an example per kind and the server's errors in place.
    await user.click(within(section).getByRole('button', { name: 'Add' }))
    const dialog = await screen.findByRole('dialog', { name: 'Add a declaration' })
    expect(within(dialog).getByRole('radio', { name: 'Consumes' })).toHaveAttribute('aria-checked', 'true')
    await user.click(within(dialog).getByRole('combobox', { name: 'Kind' }))
    await user.click(await screen.findByRole('option', { name: 'Resources' }))
    const identity = within(dialog).getByRole('textbox', { name: 'Identity' })
    expect(identity).toHaveAttribute('placeholder', 'postgres://orders-db/orders')
    await user.type(identity, 'not a url')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent("That identity doesn't fit its kind")
    await user.clear(identity)
    await user.type(identity, 'redis://cache-1')
    await user.type(within(dialog).getByRole('combobox', { name: 'Provider (optional)' }), 'billing')
    await user.type(within(dialog).getByRole('textbox', { name: 'Note (optional)' }), 'session cache')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a declaration' })).not.toBeInTheDocument())
    const consumed = await within(section).findByRole('list', { name: 'Consumed' })
    expect(consumed).toHaveTextContent('redis://cache-1')
    expect(consumed).toHaveTextContent('to billing')
    expect(consumed).toHaveTextContent('session cache')
  })

  it('fixes a relation from its panel: ignore it, or choose its provider', async () => {
    const user = userEvent.setup()
    renderApp('/mesh?edge=e10')
    const relation = await screen.findByRole('region', { name: 'rabbitmq:payments.settled' })
    expect(within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')).toHaveLength(5)
    await user.click(within(relation).getByRole('button', { name: 'Not a real dependency' }))
    const confirm = await screen.findByRole('alertdialog', { name: 'Ignore this dependency?' })
    expect(confirm).toHaveTextContent('.graphit/mesh.yaml in analytics')
    await user.click(within(confirm).getByRole('button', { name: 'Ignore it' }))
    // The relation leaves the mesh.
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 14 systems, 23 relations')
    await waitFor(() => expect(within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')).toHaveLength(4))

    // An unresolved relation gets a provider.
    await user.click(within(screen.getByRole('list', { name: 'Issues' })).getByRole('button', { name: /POST \/send/ }))
    const send = await screen.findByRole('region', { name: 'POST /send' })
    await user.click(within(send).getByRole('button', { name: 'Choose provider' }))
    const dialog = await screen.findByRole('dialog', { name: 'Add a declaration' })
    expect(within(dialog).getByRole('textbox', { name: 'Identity' })).toHaveValue('POST /send')
    const target = within(dialog).getByRole('combobox', { name: 'Provider (optional)' })
    expect(target).toHaveValue('mailer')
    await user.clear(target)
    await user.type(target, 'billing')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')).toHaveLength(3))
  })

  it('picks one candidate of an ambiguous relation', async () => {
    const user = userEvent.setup()
    renderApp('/mesh?edge=e03')
    const relation = await screen.findByRole('region', { name: 'GET /health' })
    await user.click(within(relation).getByRole('button', { name: 'Use billing as the provider' }))
    await waitFor(() => expect(within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')).toHaveLength(4))
  })

  it('offers no editing in the Broker mesh or for a resource', async () => {
    const urls = spy()
    server.use(
      http.get('/api/mesh', async () => {
        const { meshGraphFixture } = await import('@/mocks/fixtures/mesh')
        return HttpResponse.json(meshGraphFixture('default', undefined, 'broker'))
      }),
    )
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const panel = await screen.findByRole('region', { name: 'orders' })
    await within(panel).findByRole('list', { name: 'HTTP' })
    expect(within(panel).queryByRole('region', { name: /^Declarations/ })).not.toBeInTheDocument()
    expect(urls.some((u) => u.pathname === '/api/mesh/declarations')).toBe(false)
  })

  it('says when the declarations file cannot be written', async () => {
    const user = userEvent.setup()
    server.use(http.post('/api/mesh/delete', () => HttpResponse.json({ error: { code: 'declarations_unwritable' } }, { status: 500 })))
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const section = await declarationsOf(await screen.findByRole('region', { name: 'orders' }))
    await user.click(await within(section).findByRole('button', { name: 'Delete sql:tmp_*' }))
    await user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Delete' }))
    expect(await screen.findByText(/couldn't write .graphit\/mesh.yaml/)).toBeInTheDocument()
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

  it('read an outage at the default depth', async () => {
    const urls = spy()
    const { result } = renderHook(() => useMeshOutage({ project: SYSTEM.stripe }), { wrapper })
    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(urls.at(-1)?.search).toBe(`?project=${encodeURIComponent(SYSTEM.stripe)}&depth=6`)
    expect(result.current.data?.origin.node).toBe('external')
    expect(result.current.data?.systems[0]).toMatchObject({ system: { name: 'billing' }, effect: 'down', depth: 1 })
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
