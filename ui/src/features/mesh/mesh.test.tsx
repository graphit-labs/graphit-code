import type { ReactNode } from 'react'
import { describe, expect, it } from 'vitest'
import { renderHook, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { useMeshGraph, useMeshImpact, useMeshOutage, useMeshSystem } from '@/api/mesh'
import { createQueryClient } from '@/app/providers'
import { PROJECT } from '@/mocks/fixtures/ids'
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

type Written = { path: string; body: { selection: { project_id: string; project_version?: string }; input: Record<string, unknown> } }

/** Records the mesh writes the UI sends, with their bodies. */
function writes() {
  const sent: Written[] = []
  server.events.on('request:start', ({ request }) => {
    const url = new URL(request.url)
    if (request.method === 'POST' && url.pathname.startsWith('/api/mesh/')) void request.clone().json().then((body) => sent.push({ path: url.pathname, body }))
  })
  return sent
}

const graphLabel = () => screen.findByRole('img', { name: /^Mesh graph:/ })

async function openSystem(user: ReturnType<typeof userEvent.setup>, text: string, option: string | RegExp) {
  await user.type(await screen.findByRole('combobox', { name: 'Find a system' }), text)
  await user.click(await screen.findByRole('option', { name: option }))
}

const issueButtons = () => within(screen.getByRole('list', { name: 'Issues' })).getAllByRole('button')

describe('Mesh history', () => {
  const systemPanel = () => screen.getByRole('complementary', { name: 'Details' })

  it('shows the whole mesh as it was at a revision, read-only, and leads back to the latest', async () => {
    const user = userEvent.setup()
    const urls = spy()
    const { router } = renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'orders', /^orders/)
    await user.click(await screen.findByRole('tab', { name: 'History' }))
    const revisions = await screen.findByRole('list', { name: 'Revisions' })
    const [latest, first] = within(revisions).getAllByRole('listitem', { name: /^Revision \d+$/ })
    expect(within(latest!).getByText('Latest')).toBeInTheDocument()
    expect(within(within(latest!).getByRole('list', { name: 'Changes in revision 2' })).getByText('GET /legacy/{}')).toBeInTheDocument()
    expect(within(latest!).queryByRole('button', { name: 'View the mesh then' })).not.toBeInTheDocument()

    // What changed since then, without leaving the latest mesh.
    await user.click(within(first!).getByRole('button', { name: 'Compare with the latest' }))
    expect(within(await within(first!).findByRole('list', { name: 'Changes since revision 1' })).getByText('Removed')).toBeInTheDocument()

    expect(screen.getByText('Mesh file')).toBeInTheDocument()
    await user.click(within(first!).getByRole('button', { name: 'View the mesh then' }))
    expect(await screen.findByText(/^Mesh as of /)).toBeInTheDocument()
    expect(router.state.location.search).toContain('at=')
    await waitFor(() => expect(urls.some((url) => url.pathname === '/api/mesh/system' && url.searchParams.has('at'))).toBe(true))
    expect((await within(systemPanel()).findAllByText('GET /legacy/{}')).length).toBeGreaterThan(0)
    expect(screen.queryByText('Mesh file')).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Back to the latest' }))
    expect(router.state.location.search).not.toContain('at=')
    expect(await screen.findByText('Mesh file')).toBeInTheDocument()
  })

  it('finds a removed entry and opens its system as it was', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/mesh')
    await graphLabel()
    await user.click(screen.getByRole('button', { name: 'History' }))
    const dialog = await screen.findByRole('dialog', { name: 'Mesh history' })
    await user.type(within(dialog).getByRole('searchbox', { name: 'Search every revision' }), 'legacy')
    const results = await within(dialog).findByRole('list', { name: 'Entries found' })
    const hit = within(results).getAllByRole('button')[0]!
    expect(within(hit).getByText('Removed')).toBeInTheDocument()
    await user.click(hit)
    await waitFor(() => expect(router.state.location.search).toMatch(/at=.*system=|system=.*at=/))
    expect(await screen.findByText(/^Mesh as of /)).toBeInTheDocument()
  })

  it('shows the mesh at a chosen moment, empty before anything was recorded', async () => {
    const user = userEvent.setup()
    renderApp('/mesh')
    await graphLabel()
    await user.click(screen.getByRole('button', { name: 'History' }))
    const field = await screen.findByLabelText('Show the mesh as it was at')
    await user.type(field, '2020-01-02T10:00')
    await user.click(screen.getByRole('button', { name: 'Show' }))
    expect(await screen.findByText('No mesh at that moment')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Add the first relation' })).not.toBeInTheDocument()
  })
})

describe('Mesh page', () => {
  it('is in the navigation and draws every system and relation', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/now')
    const nav = screen.getAllByRole('navigation', { name: 'Main' })[0]!
    await user.click(await within(nav).findByRole('link', { name: 'Mesh' }))
    await waitFor(() => expect(router.state.location.pathname).toBe('/mesh'))
    expect(await screen.findByRole('heading', { level: 1, name: 'Mesh' })).toBeInTheDocument()
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 16 systems, 23 relations')
    expect(screen.getByText("This machine's projects")).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Legend' }))
    const legend = await screen.findByRole('dialog', { name: 'Legend' })
    expect(within(legend).getByText('Drift')).toBeInTheDocument()
    expect(within(legend).getByText(/doesn't list what the consumer uses/)).toBeInTheDocument()
    expect(within(legend).getByText("Project whose mesh isn't here")).toBeInTheDocument()
    expect(within(legend).queryByText('Ambiguous')).not.toBeInTheDocument()
  })

  it('filters relations by kind and status without losing systems', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/mesh')
    await graphLabel()
    await user.click(within(screen.getByRole('group', { name: 'Kinds' })).getByRole('button', { name: 'gRPC' }))
    // Resources, outside systems and projects whose mesh isn't here leave with their edges.
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 11 systems, 2 relations')
    await user.click(within(screen.getByRole('group', { name: 'Statuses' })).getByRole('button', { name: 'Drift' }))
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 11 systems, 1 relations')
    expect(router.state.location.search).toBe('?kinds=grpc&statuses=drift')
    await user.click(screen.getByRole('button', { name: 'Clear filters' }))
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 16 systems, 23 relations')
  })

  it('shows every version on request', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    expect(urls.at(-1)?.searchParams.get('version')).toBe('default')
    await user.click(screen.getByRole('radio', { name: 'All versions' }))
    // Still one node per system; the other versions' edges join the graph.
    await waitFor(() => expect(screen.getByRole('img', { name: /^Mesh graph:/ })).toHaveAccessibleName('Mesh graph: 16 systems, 25 relations'))
    expect(urls.at(-1)?.searchParams.get('version')).toBe('all')
    const issues = screen.getByRole('list', { name: 'Issues' })
    const release = within(issues).getByRole('button', { name: /orders@release\/1 → inventory@main/ })
    await user.click(release)
    const relation = await screen.findByRole('region', { name: 'inventory.Stock/Reserve' })
    expect(within(relation).getByRole('button', { name: 'orders@release/1' })).toBeInTheDocument()
    expect(within(relation).getByRole('button', { name: 'inventory@main' })).toBeInTheDocument()
  })

  it('opens a found system: its description, what it provides and consumes, its edges and evidence, per version', async () => {
    const user = userEvent.setup()
    const urls = spy()
    const { router } = renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'orders-svc', 'orders main')
    const panel = await screen.findByRole('region', { name: 'orders' })
    expect(router.state.location.search).toContain(`system=${SYSTEM.orders}`)
    expect(within(panel).getAllByText('Takes, tracks and fulfils orders.')).not.toHaveLength(0)
    const http = await within(panel).findByRole('list', { name: 'HTTP' })
    expect(within(http).getByText('GET /orders/{}/items')).toBeInTheDocument()
    expect(within(http).getAllByText('Agent')).not.toHaveLength(0)
    expect(within(panel).getByRole('list', { name: 'Topics and queues' })).toHaveTextContent('published by the outbox relay')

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
    // The mesh file of that version is the one edited.
    await waitFor(() => expect(urls.some((u) => u.pathname === '/api/mesh/file' && u.searchParams.get('version') === 'release/1')).toBe(true))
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

  it('draws a project whose mesh is not here from the systems that point at it, without an editor', async () => {
    const user = userEvent.setup()
    const urls = spy()
    renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'mailer', /^mailer/)
    const panel = await screen.findByRole('region', { name: 'mailer' })
    expect(within(panel).getByText('Mesh not here')).toBeInTheDocument()
    expect(panel).toHaveTextContent('its mesh is not here')
    expect(panel).toHaveTextContent(SYSTEM.mailer)
    expect(within(panel).getByRole('list', { name: 'Inbound' })).toHaveTextContent('from notifications')
    expect(within(panel).queryByRole('region', { name: 'Mesh file' })).not.toBeInTheDocument()
    expect(urls.some((u) => (u.pathname === '/api/mesh/system' || u.pathname === '/api/mesh/file') && u.searchParams.get('project') === SYSTEM.mailer)).toBe(false)
    // The search says so too.
    await user.type(screen.getByRole('combobox', { name: 'Find a system' }), 'mail')
    expect(await screen.findByRole('option', { name: /mailer.*Mesh not here/ })).toBeInTheDocument()
  })

  it('names an outside system after its registration, with its hosts and note', async () => {
    const user = userEvent.setup()
    renderApp('/mesh')
    await graphLabel()
    await openSystem(user, 'api.stripe.com', /^Stripe/)
    const panel = await screen.findByRole('region', { name: 'Stripe' })
    expect(panel).toHaveTextContent('Outside system')
    expect(panel).toHaveTextContent('external:stripe')
    expect(panel).toHaveTextContent('api.stripe.com')
    expect(panel).toHaveTextContent('Card payments and refunds.')
    expect(within(within(panel).getByRole('list', { name: 'Used by' })).getByRole('button', { name: 'billing' })).toBeInTheDocument()
  })

  it('lists the issues, filters them and focuses a relation with its note and evidence', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/mesh')
    await graphLabel()
    expect(issueButtons()).toHaveLength(4)
    expect(screen.queryByRole('radio', { name: /^Ambiguous/ })).not.toBeInTheDocument()
    await user.click(screen.getByRole('radio', { name: /^Drift/ }))
    expect(issueButtons()).toHaveLength(2)
    await user.click(screen.getByRole('radio', { name: /^Unresolved/ }))
    const unresolved = issueButtons()
    expect(unresolved.map((b) => b.textContent)).toEqual([expect.stringMatching(/rabbitmq:payments\.settled.*no target named/), expect.stringContaining('notifications → mailer')])

    await user.click(unresolved[1]!)
    const relation = await screen.findByRole('region', { name: 'POST /send' })
    expect(relation).toHaveTextContent('Unresolved')
    expect(relation).toHaveTextContent('Person')
    expect(relation).toHaveTextContent('mailer base URL comes from MAILER_URL')
    expect(within(relation).getByRole('list', { name: 'Evidence' })).toHaveTextContent('src/mail/client.kt:22')
    expect(router.state.location.search).toBe('?edge=e13')
    expect(unresolved[1]).toHaveAttribute('aria-current', 'true')

    // From the relation to its consumer.
    await user.click(within(relation).getByRole('button', { name: 'notifications@main' }))
    expect(await screen.findByRole('region', { name: 'notifications' })).toBeInTheDocument()
  })

  it('explains an empty mesh: agents keep it current, and the first relation can be added here', async () => {
    const user = userEvent.setup()
    server.use(http.get('/api/mesh', () => HttpResponse.json({ format: 'graphit.mesh.graph/v2', scope: 'local', systems: [], edges: [] })))
    renderApp('/mesh')
    expect(await screen.findByText('No systems in the mesh yet')).toBeInTheDocument()
    expect(screen.getByText(/Agents keep the mesh current as they work/)).toBeInTheDocument()
    expect(screen.getByText('.graphit/mesh.yaml')).toBeInTheDocument()
    expect(screen.queryByRole('img', { name: /^Mesh graph:/ })).not.toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: 'Add the first relation' }))
    expect(await screen.findByRole('dialog', { name: 'Add a relation' })).toHaveTextContent('graphit-code')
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

describe('Mesh file editor', () => {
  const editorOf = async (system: string) => within(await screen.findByRole('region', { name: system })).findByRole('region', { name: 'Mesh file' })
  const dialog = (name: string) => screen.findByRole('dialog', { name })

  async function pickTarget(user: ReturnType<typeof userEvent.setup>, scope: HTMLElement, text: string, option: RegExp) {
    await user.type(within(scope).getByRole('combobox', { name: 'Uses' }), text)
    await user.click(await screen.findByRole('option', { name: option }))
  }

  it('shows the file and edits the description and aliases', async () => {
    const user = userEvent.setup()
    const sent = writes()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const editor = await editorOf('orders')
    expect(editor).toHaveTextContent('.graphit/mesh.yaml')
    expect(await within(editor).findByText('Takes, tracks and fulfils orders.')).toBeInTheDocument()
    expect(within(editor).getByRole('list', { name: 'Provided' })).toHaveTextContent('kafka:orders.created')
    expect(within(editor).getByRole('list', { name: 'Consumed' })).toHaveTextContent(/inventory\.Stock\/Reserve.*to inventory/)
    expect(within(editor).getByRole('list', { name: 'Resources' })).toHaveTextContent(/postgres:\/\/orders-db\/orders.*Uses/)

    // The description, inline.
    await user.click(within(editor).getByRole('button', { name: 'Edit the description' }))
    const description = within(editor).getByRole('textbox', { name: 'Description' })
    await user.clear(description)
    await user.type(description, 'Order lifecycle{Enter}')
    expect(await within(editor).findByText('Order lifecycle')).toBeInTheDocument()
    expect(sent.at(-1)).toEqual({ path: '/api/mesh/save', body: { selection: { project_id: SYSTEM.orders, project_version: 'main' }, input: { side: 'description', identity: 'Order lifecycle' } } })

    // An alias is added in place, and removed after a confirmation.
    await user.type(within(editor).getByRole('textbox', { name: 'New alias' }), 'Orders-API')
    await user.click(within(editor).getByRole('button', { name: 'Add alias' }))
    expect(await within(editor).findByText('orders-api')).toBeInTheDocument()
    await user.click(within(editor).getByRole('button', { name: 'Remove alias orders.internal' }))
    const confirm = await screen.findByRole('alertdialog', { name: 'Delete this entry?' })
    expect(confirm).toHaveTextContent('Removes orders.internal from .graphit/mesh.yaml in orders')
    await user.click(within(confirm).getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(within(editor).queryByText('orders.internal')).not.toBeInTheDocument())
    expect(sent.at(-1)?.body.input).toEqual({ side: 'alias', identity: 'orders.internal' })
    // The UI never claims an origin: the daemon records its writes as a person's.
    expect(sent.every((w) => !('origin' in w.body.input))).toBe(true)
  })

  it('refuses an alias another system goes by', async () => {
    const user = userEvent.setup()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const editor = await editorOf('orders')
    await user.type(await within(editor).findByRole('textbox', { name: 'New alias' }), 'billing')
    await user.click(within(editor).getByRole('button', { name: 'Add alias' }))
    const alert = await within(editor).findByRole('alert')
    expect(alert).toHaveTextContent('Another system already goes by that name.')
    expect(within(alert).getByRole('list', { name: 'Systems it may be' })).toHaveTextContent('billing')
    expect(within(alert).queryByRole('button', { name: 'It is a different system' })).not.toBeInTheDocument()
  })

  it('adds and removes what a system provides and consumes, picking the target from a lookup', async () => {
    const user = userEvent.setup()
    const sent = writes()
    const urls = spy()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const editor = await editorOf('orders')
    await within(editor).findByRole('list', { name: 'Provided' })

    // Provides: no target.
    await user.click(within(editor).getByRole('button', { name: 'Add relation' }))
    let form = await dialog('Add a relation')
    await user.click(within(form).getByRole('radio', { name: 'Provides' }))
    expect(within(form).queryByRole('combobox', { name: 'Uses' })).not.toBeInTheDocument()
    await user.type(within(form).getByRole('textbox', { name: 'Identity' }), 'POST /orders')
    await user.type(within(form).getByRole('textbox', { name: 'Where in the code (optional)' }), 'src/http/orders.rs:90')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a relation' })).not.toBeInTheDocument())
    const provided = within(editor).getByRole('list', { name: 'Provided' })
    await waitFor(() => expect(provided).toHaveTextContent(/POST \/orders.*Person.*src\/http\/orders\.rs:90/))
    expect(sent.at(-1)?.body.input).toEqual({ side: 'provides', kind: 'http', identity: 'POST /orders', evidence: [{ path: 'src/http/orders.rs', line: 90 }] })

    // Consumes: the target comes from a debounced lookup, exact matches first.
    await user.click(within(editor).getByRole('button', { name: 'Add relation' }))
    form = await dialog('Add a relation')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    expect(await within(form).findByRole('alert')).toHaveTextContent('Enter an identity.')
    await user.click(within(form).getByRole('combobox', { name: 'Kind' }))
    await user.click(await screen.findByRole('option', { name: 'gRPC' }))
    await user.type(within(form).getByRole('textbox', { name: 'Identity' }), 'inventory.Stock/Check')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    expect(await within(form).findByRole('alert')).toHaveTextContent('Choose the system it uses.')
    await pickTarget(user, form, 'invent', /^inventory/)
    expect(urls.find((u) => u.pathname === '/api/mesh/lookup')?.searchParams.get('query')).toBe('invent')
    expect(within(form).getByTestId('mesh-target')).toHaveTextContent('inventory')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a relation' })).not.toBeInTheDocument())
    expect(sent.at(-1)?.body.input).toEqual({ side: 'consumes', kind: 'grpc', identity: 'inventory.Stock/Check', target: SYSTEM.inventory })
    await waitFor(() => expect(within(editor).getByRole('list', { name: 'Consumed' })).toHaveTextContent(/inventory\.Stock\/Check.*to inventory/))
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 16 systems, 24 relations')

    // Removing the drifting dependency also clears its issue.
    expect(issueButtons()).toHaveLength(4)
    await user.click(within(editor).getByRole('button', { name: 'Delete inventory.Stock/Reserve' }))
    await user.click(within(await screen.findByRole('alertdialog', { name: 'Delete this entry?' })).getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(issueButtons()).toHaveLength(3))
    expect(sent.at(-1)).toMatchObject({ path: '/api/mesh/delete', body: { input: { side: 'consumes', kind: 'grpc', identity: 'inventory.Stock/Reserve', target: SYSTEM.inventory } } })
  })

  it('flags similar names in the lookup as maybe the same system', async () => {
    const user = userEvent.setup()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const editor = await editorOf('orders')
    await user.click(await within(editor).findByRole('button', { name: 'Add relation' }))
    const form = await dialog('Add a relation')
    await user.type(within(form).getByRole('combobox', { name: 'Uses' }), 'billings')
    const option = await screen.findByRole('option', { name: /^billing/ })
    expect(option).toHaveTextContent('May be the same system')
  })

  it('adds a resource and registers an outside system', async () => {
    const user = userEvent.setup()
    const sent = writes()
    renderApp(`/mesh?system=${SYSTEM.orders}`)
    const editor = await editorOf('orders')
    await user.click(await within(editor).findByRole('button', { name: 'Add resource' }))
    let form = await dialog('Add a resource')
    expect(within(form).getByRole('radio', { name: 'Uses' })).toHaveAttribute('aria-checked', 'true')
    const identity = within(form).getByRole('textbox', { name: 'Resource' })
    expect(identity).toHaveAttribute('placeholder', 'postgres://orders-db/orders')
    await user.type(identity, 'not a url')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    expect(await within(form).findByRole('alert')).toHaveTextContent('A resource is engine://host[/name]')
    await user.clear(identity)
    await user.type(identity, 'redis://cache-1')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a resource' })).not.toBeInTheDocument())
    await waitFor(() => expect(within(editor).getByRole('list', { name: 'Resources' })).toHaveTextContent('redis://cache-1'))
    expect(sent.at(-1)?.body.input).toEqual({ side: 'consumes', kind: 'resource', identity: 'redis://cache-1' })

    await user.click(within(editor).getByRole('button', { name: 'Register outside system' }))
    form = await dialog('Register an outside system')
    await user.type(within(form).getByRole('textbox', { name: 'Name' }), 'Twilio')
    expect(form).toHaveTextContent('Its node is external:twilio.')
    await user.type(within(form).getByRole('textbox', { name: 'Hosts and other names (optional)' }), 'api.twilio.com')
    await user.type(within(form).getByRole('textbox', { name: 'Note (optional)' }), 'SMS')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Register an outside system' })).not.toBeInTheDocument())
    const externals = await within(editor).findByRole('list', { name: 'Outside systems' })
    expect(externals).toHaveTextContent(/Twilio.*external:twilio.*api\.twilio\.com.*SMS/)
    expect(sent.at(-1)?.body.input).toEqual({ side: 'external', identity: 'Twilio', name: 'Twilio', aliases: ['api.twilio.com'], note: 'SMS' })
  })

  it('retries a registration with confirm_distinct once it is confirmed as a different system', async () => {
    const user = userEvent.setup()
    const sent = writes()
    renderApp(`/mesh?system=${SYSTEM.analytics}`)
    const editor = await editorOf('analytics')
    await user.click(await within(editor).findByRole('button', { name: 'Register outside system' }))
    const form = await dialog('Register an outside system')
    await user.type(within(form).getByRole('textbox', { name: 'Name' }), 'Stripe API')
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    const alert = await within(form).findByRole('alert')
    expect(alert).toHaveTextContent('A system with a similar name is already registered.')
    // The daemon's words, and the system it named, by name.
    expect(alert).toHaveTextContent('may already be registered as Stripe (external:stripe, external)')
    expect(await within(alert).findByRole('button', { name: 'Use Stripe' })).toBeInTheDocument()
    await user.click(within(alert).getByRole('button', { name: 'It is a different system' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Register an outside system' })).not.toBeInTheDocument())
    expect(sent.at(-1)?.body.input).toEqual({ side: 'external', identity: 'Stripe API', name: 'Stripe API', confirm_distinct: ['external:stripe'] })
    expect(await within(editor).findByRole('list', { name: 'Outside systems' })).toHaveTextContent(/Stripe API.*external:stripe-api/)
  })

  it('points at the registered system a conflict offers instead of registering a second name', async () => {
    const user = userEvent.setup()
    const sent = writes()
    renderApp(`/mesh?system=${SYSTEM.notifications}`)
    const editor = await editorOf('notifications')
    await user.click(await within(editor).findByRole('button', { name: 'Add relation' }))
    const form = await dialog('Add a relation')
    await user.type(within(form).getByRole('textbox', { name: 'Identity' }), 'POST /v2/send')
    // A project not installed here, by an id other than the one already registered under its name.
    await user.click(within(form).getByRole('button', { name: 'A project not installed here' }))
    await user.type(within(form).getByRole('textbox', { name: 'Project id' }), '01JM8MA1LER5S6T7V8W9X0Y1Z3')
    await user.type(within(form).getByRole('textbox', { name: 'Project name' }), 'mailer')
    await user.click(within(form).getByRole('button', { name: 'Use this project' }))
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    expect(sent.at(-1)?.body.input).toMatchObject({ target: '01JM8MA1LER5S6T7V8W9X0Y1Z3', target_name: 'mailer' })
    const alert = await within(form).findByRole('alert')
    expect(alert).toHaveTextContent('A system with a similar name is already registered.')
    await user.click(await within(alert).findByRole('button', { name: 'Use mailer' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a relation' })).not.toBeInTheDocument())
    expect(sent.at(-1)?.body.input).toEqual({ side: 'consumes', kind: 'http', identity: 'POST /v2/send', target: SYSTEM.mailer })
    await waitFor(() => expect(within(editor).getByRole('list', { name: 'Consumed' })).toHaveTextContent(/POST \/v2\/send.*to mailer/))
  })

  it('explains an unknown target and offers the similar systems the daemon named', async () => {
    const user = userEvent.setup()
    const sent = writes()
    server.use(
      http.post(
        '/api/mesh/save',
        () =>
          HttpResponse.json(
            {
              error: {
                code: 'target_unknown',
                message: `No registered system is named \`inventry\`. Similar: inventory (${SYSTEM.inventory}, project). Use one of their ids; for a Graphit project not installed here pass its project id (from Hub search) with \`target_name\`; register a system outside Graphit with side \`external\` first.`,
              },
            },
            { status: 404 },
          ),
        { once: true },
      ),
    )
    renderApp(`/mesh?system=${SYSTEM.gateway}`)
    const editor = await editorOf('edge-gateway')
    await user.click(await within(editor).findByRole('button', { name: 'Add relation' }))
    const form = await dialog('Add a relation')
    await user.type(within(form).getByRole('textbox', { name: 'Identity' }), 'GET /stock')
    await pickTarget(user, form, 'analytics', /^analytics/)
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    const alert = await within(form).findByRole('alert')
    expect(alert).toHaveTextContent('No registered system has that name.')
    expect(alert).toHaveTextContent('Similar: inventory')
    // Not a conflict to confirm: only a system to choose.
    expect(within(alert).queryByRole('button', { name: 'It is a different system' })).not.toBeInTheDocument()
    await user.click(await within(alert).findByRole('button', { name: 'Use inventory' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Add a relation' })).not.toBeInTheDocument())
    expect(sent.at(-1)?.body.input).toMatchObject({ identity: 'GET /stock', target: SYSTEM.inventory })
  })

  it('invites the first relation while a mesh file is empty', async () => {
    const user = userEvent.setup()
    renderApp(`/mesh?system=${SYSTEM.reports}`)
    const editor = await editorOf('reports')
    expect(await within(editor).findByText("This system's mesh is empty")).toBeInTheDocument()
    expect(editor).toHaveTextContent('Agents keep the mesh current as they write, edit and read the code')
    await user.click(within(editor).getByRole('button', { name: 'Add the first relation' }))
    const form = await dialog('Add a relation')
    await user.type(within(form).getByRole('textbox', { name: 'Identity' }), 'GET /orders/{{id}')
    await pickTarget(user, form, 'orders', /^orders/)
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(within(editor).getByRole('list', { name: 'Consumed' })).toHaveTextContent(/GET \/orders\/\{\}.*to orders/))
    expect(within(editor).queryByText("This system's mesh is empty")).not.toBeInTheDocument()
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 16 systems, 24 relations')
  })

  it("invites the current project's first relation above the graph", async () => {
    const user = userEvent.setup()
    server.use(
      http.get('/api/mesh/file', ({ request }) =>
        new URL(request.url).searchParams.get('project') === PROJECT.code
          ? HttpResponse.json({ format: 'graphit.mesh.file/v1', system: { id: PROJECT.code, name: 'graphit-code' }, version: 'simplify', mesh: {}, file: '.graphit/mesh.yaml' })
          : undefined,
      ),
    )
    renderApp('/mesh')
    const callout = await screen.findByRole('region', { name: 'Empty mesh file' })
    expect(callout).toHaveTextContent('graphit-code has no relations recorded yet')
    await user.click(within(callout).getByRole('button', { name: 'Add the first relation' }))
    expect(await dialog('Add a relation')).toHaveTextContent('graphit-code')
  })

  it('retargets a drifting dependency: saves the new target, then removes the old', async () => {
    const user = userEvent.setup()
    const sent = writes()
    const { router } = renderApp('/mesh?edge=e05')
    const relation = await screen.findByRole('region', { name: 'inventory.Stock/Reserve' })
    expect(relation).toHaveTextContent('Fix this relation')
    await user.click(within(relation).getByRole('button', { name: 'Retarget' }))
    const form = await dialog('Retarget this dependency')
    await pickTarget(user, form, 'billing', /^billing/)
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Retarget this dependency' })).not.toBeInTheDocument())
    expect(sent.map((w) => [w.path, w.body.input.target])).toEqual([
      ['/api/mesh/save', SYSTEM.billing],
      ['/api/mesh/delete', SYSTEM.inventory],
    ])
    expect(sent[0]!.body.input).toMatchObject({ side: 'consumes', kind: 'grpc', identity: 'inventory.Stock/Reserve', evidence: [{ path: 'src/clients/stock.rs', line: 31, end_line: 33 }] })
    // The consumer opens with its new relation.
    await waitFor(() => expect(router.state.location.search).toBe(`?system=${SYSTEM.orders}`))
    expect(await screen.findByRole('region', { name: 'orders' })).toBeInTheDocument()
    await waitFor(() => expect(issueButtons()).toHaveLength(4))
    expect(screen.getByRole('list', { name: 'Issues' })).toHaveTextContent('orders → billing')
  })

  it('retargets a dependency without a target in three steps, keeping the new entry', async () => {
    const user = userEvent.setup()
    const sent = writes()
    renderApp('/mesh?edge=e10')
    const relation = await screen.findByRole('region', { name: 'rabbitmq:payments.settled' })
    await user.click(within(relation).getByRole('button', { name: 'Retarget' }))
    const form = await dialog('Retarget this dependency')
    await pickTarget(user, form, 'billing', /^billing/)
    await user.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Retarget this dependency' })).not.toBeInTheDocument())
    expect(sent.map((w) => [w.path, w.body.input.target])).toEqual([
      ['/api/mesh/save', SYSTEM.billing],
      ['/api/mesh/delete', undefined],
      ['/api/mesh/save', SYSTEM.billing],
    ])
    expect(sent[0]!.body.input).toMatchObject({ note: 'no one has said who publishes it yet' })
    const editor = await editorOf('analytics')
    await waitFor(() => expect(within(editor).getByRole('list', { name: 'Consumed' })).toHaveTextContent(/rabbitmq:payments\.settled.*to billing/))
  })

  it('removes a dependency from its relation after a confirmation', async () => {
    const user = userEvent.setup()
    const sent = writes()
    renderApp('/mesh?edge=e13')
    const relation = await screen.findByRole('region', { name: 'POST /send' })
    await user.click(within(relation).getByRole('button', { name: 'Remove dependency' }))
    const confirm = await screen.findByRole('alertdialog', { name: 'Remove this dependency?' })
    expect(confirm).toHaveTextContent('Removes POST /send (HTTP) from .graphit/mesh.yaml in notifications')
    await user.click(within(confirm).getByRole('button', { name: 'Remove it' }))
    await waitFor(() => expect(issueButtons()).toHaveLength(3))
    expect(sent.at(-1)).toEqual({ path: '/api/mesh/delete', body: { selection: { project_id: SYSTEM.notifications, project_version: 'main' }, input: { side: 'consumes', kind: 'http', identity: 'POST /send', target: SYSTEM.mailer } } })
    // Its target had no other system pointing at it: it leaves the graph.
    expect(await graphLabel()).toHaveAccessibleName('Mesh graph: 15 systems, 22 relations')
  })

  it('offers no fix for a resolved relation', async () => {
    renderApp('/mesh?edge=e01')
    const relation = await screen.findByRole('region', { name: 'GET /orders/{}' })
    expect(within(relation).queryByRole('button', { name: 'Retarget' })).not.toBeInTheDocument()
    expect(within(relation).queryByRole('button', { name: 'Remove dependency' })).not.toBeInTheDocument()
  })

  it('offers no editing in the Broker mesh', async () => {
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
    expect(within(panel).queryByRole('region', { name: 'Mesh file' })).not.toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Empty mesh file' })).not.toBeInTheDocument()
    expect(urls.some((u) => u.pathname === '/api/mesh/file')).toBe(false)
  })

  it('offers no fix for a Broker relation', async () => {
    server.use(
      http.get('/api/mesh', async () => {
        const { meshGraphFixture } = await import('@/mocks/fixtures/mesh')
        return HttpResponse.json(meshGraphFixture('default', undefined, 'broker'))
      }),
    )
    renderApp('/mesh?edge=e05')
    const relation = await screen.findByRole('region', { name: 'inventory.Stock/Reserve' })
    expect(relation).toHaveTextContent('Drift')
    expect(within(relation).queryByRole('button', { name: 'Retarget' })).not.toBeInTheDocument()
  })

  it('says when an outside system is still in use, and when the file cannot be written', async () => {
    const user = userEvent.setup()
    renderApp(`/mesh?system=${SYSTEM.billing}`)
    const editor = await editorOf('billing')
    await user.click(await within(editor).findByRole('button', { name: 'Delete Stripe' }))
    await user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Delete' }))
    expect(await screen.findByText('Dependencies still point at this outside system. Remove or retarget them first.')).toBeInTheDocument()

    server.use(http.post('/api/mesh/delete', () => HttpResponse.json({ error: { code: 'mesh_file_unwritable' } }, { status: 500 })))
    await user.click(within(editor).getByRole('button', { name: 'Delete POST /v1/charges' }))
    await user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Delete' }))
    expect(await screen.findByText(/couldn't write .graphit\/mesh.yaml/)).toBeInTheDocument()
  })
})

describe('mesh hooks', () => {
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={createQueryClient()}>{children}</QueryClientProvider>

  it('read the graph with its version mode and moment', async () => {
    const urls = spy()
    const { result } = renderHook(() => useMeshGraph('all', '2020-01-01T00:00:00Z'), { wrapper })
    await waitFor(() => expect(result.current.isSuccess).toBe(true))
    expect(urls.at(-1)?.search).toBe('?version=all&at=2020-01-01T00%3A00%3A00Z')
    expect(result.current.data?.edges).toEqual([])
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
    expect(result.current.data?.origin).toMatchObject({ node: 'external', name: 'Stripe' })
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
