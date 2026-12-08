import { describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { server } from '@/mocks/node'
import { renderApp } from '@/test/render'

type Body = { text: string; kinds?: string[]; scope?: string; since?: string; until?: string; sort?: string; period?: string; mode?: string }

/** Records the bodies the UI sends to the unified search. */
function spy() {
  const bodies: Body[] = []
  server.events.on('request:start', async ({ request }) => {
    if (new URL(request.url).pathname === '/api/search') bodies.push((await request.clone().json()) as Body)
  })
  return bodies
}

describe('Search', () => {
  it('finds every kind at once and links each match to its page', async () => {
    renderApp('/search?q=search')
    const results = await screen.findByRole('list', { name: 'Results' })
    expect(await within(results).findByRole('link', { name: /AST search defaults to hybrid/ })).toHaveAttribute('href', expect.stringMatching(/^\/memory\/project\//))
    expect(within(results).getByRole('link', { name: /Why does AST search default to hybrid\?/ })).toHaveAttribute('href', expect.stringMatching(/^\/answers\/user\//))
    expect(within(results).getByRole('link', { name: /Code screen: search, source/ })).toHaveAttribute('href', expect.stringMatching(/^\/work\/tasks\//))
    expect(within(results).getByRole('link', { name: /search_entities/ })).toHaveAttribute('href', expect.stringMatching(/^\/code\/symbol\//))
    const sources = screen.getByRole('list', { name: 'Sources' })
    expect(within(sources).getByText('Code: 3')).toBeInTheDocument()
    expect(within(sources).getByText('Your Answers: 1')).toBeInTheDocument()
    expect(within(sources).getByText('Personal memories: 0')).toBeInTheDocument()
  })

  it('filters by kind, owner and period', async () => {
    const user = userEvent.setup()
    const sent = spy()
    renderApp('/search?q=search')
    const results = await screen.findByRole('list', { name: 'Results' })
    await within(results).findByRole('link', { name: /search_entities/ })

    const kinds = screen.getByRole('group', { name: 'Kinds' })
    await user.click(within(kinds).getByRole('button', { name: 'Code' }))
    expect(within(kinds).getByRole('button', { name: 'Code' })).toHaveAttribute('aria-pressed', 'true')
    await waitFor(() => expect(within(screen.getByRole('list', { name: 'Results' })).queryByRole('link', { name: /AST search defaults/ })).not.toBeInTheDocument())
    expect(within(screen.getByRole('list', { name: 'Results' })).getAllByRole('link')).toHaveLength(3)
    expect(sent.at(-1)).toMatchObject({ text: 'search', kinds: ['ast'] })
    await user.click(within(kinds).getByRole('button', { name: 'Memories' }))
    await waitFor(() => expect(sent.at(-1)).toMatchObject({ kinds: ['ast', 'memory'] }))
    await user.click(within(kinds).getByRole('button', { name: 'Code' }))
    await user.click(within(kinds).getByRole('button', { name: 'Memories' }))
    // Every kind again (the first answer, from the cache).
    expect(within(kinds).getByRole('button', { name: 'Code' })).toHaveAttribute('aria-pressed', 'false')
    expect(await within(screen.getByRole('list', { name: 'Results' })).findByRole('link', { name: /AST search defaults/ })).toBeInTheDocument()

    await user.click(screen.getByRole('radio', { name: 'Personal' }))
    await waitFor(() => expect(sent.at(-1)).toMatchObject({ scope: 'user' }))
    expect(await within(screen.getByRole('list', { name: 'Sources' })).findByText('Your Answers: 1')).toBeInTheDocument()
    expect(within(screen.getByRole('list', { name: 'Sources' })).queryByText(/^Code/)).not.toBeInTheDocument()

    await user.click(screen.getByRole('combobox', { name: 'Period' }))
    await user.click(await screen.findByRole('option', { name: 'Last 7 days' }))
    await waitFor(() => expect(sent.at(-1)).toMatchObject({ since: '7d', scope: 'user' }))
    expect(sent.at(-1)).not.toHaveProperty('until')
  })

  it('lays the matches out on a timeline with counts per kind', async () => {
    const sent = spy()
    renderApp('/search?q=search&sort=timeline')
    const timeline = await screen.findByRole('list', { name: 'Timeline' })
    expect(await screen.findByRole('heading', { name: 'Timeline by Day' })).toBeInTheDocument()
    expect(sent.at(-1)).toMatchObject({ sort: 'timeline' })
    const periods = within(timeline).getAllByRole('heading', { level: 3 })
    expect(periods).toHaveLength(3)
    expect(periods.at(-1)).toHaveTextContent('Undated (code)')
    const first = periods[0]!.closest('li')!
    expect(first).toHaveTextContent('2 matches')
    const counts = within(first).getByLabelText('Matches by kind')
    expect(counts).toHaveTextContent('Memories 1')
    expect(counts).toHaveTextContent('Answers 1')
    expect(within(first).getAllByRole('link')).toHaveLength(2)
    const undated = periods.at(-1)!.closest('li')!
    expect(undated).toHaveTextContent('3 matches')
    expect(within(undated).getByLabelText('Matches by kind')).toHaveTextContent('Code 3')
    expect(screen.getByRole('combobox', { name: 'Group by' })).toHaveTextContent('Automatic')
  })

  it('says which sources were skipped, degraded or failed', async () => {
    server.use(
      http.post('/api/search', () =>
        HttpResponse.json({
          mode: 'hybrid',
          sort: 'relevance',
          total: 1,
          hits: [{ kind: 'task', id: 'task-1', scope: 'project', title: 'Webhook retries', score: 0.5, created_at: null, updated_at: '2026-12-01T10:00:00Z', version: 'simplify' }],
          legs: [
            { status: 'ok', kind: 'task', scope: 'project', count: 1 },
            { status: 'skipped', reason: 'disabled', kind: 'memory', scope: 'user', count: 0 },
            { status: 'degraded', reason: 'model_unavailable', kind: 'ast', scope: 'project', count: 0 },
            { status: 'failed', code: 'index_corrupt', kind: 'knowledge', scope: 'project', count: 0 },
          ],
        }),
      ),
    )
    renderApp('/search?q=retries')
    const sources = await screen.findByRole('list', { name: 'Sources' })
    expect(await within(sources).findByText('Tasks: 1')).toBeInTheDocument()
    expect(within(sources).getByText('Personal memories: Skipped · turned off')).toBeInTheDocument()
    expect(within(sources).getByText('Code: Words only · no embedding model')).toBeInTheDocument()
    expect(within(sources).getByText('Docs: Failed · index corrupt')).toBeInTheDocument()
    expect(within(screen.getByRole('list', { name: 'Results' })).getByRole('link', { name: /Webhook retries/ })).toBeInTheDocument()
  })

  it('shows markdown snippets as text, never as markup', async () => {
    server.use(
      http.post('/api/search', () =>
        HttpResponse.json({
          mode: 'hybrid',
          sort: 'relevance',
          total: 2,
          hits: [
            { kind: 'memory', id: 'm-1', scope: 'project', title: 'Refund retries', snippet: '## Retries\n\nRefunds retry **three** times _and_ log `retry_count`. <img src=x onerror=alert(1)> [docs](https://example.com)', score: 0.5, created_at: null, updated_at: '2026-12-01T10:00:00Z', version: 'main' },
            { kind: 'ast', id: 'k1:init', scope: 'project', title: '__init__', snippet: 'Method pkg/__init__.py:3', score: 0.4, created_at: null, updated_at: null, version: 'main' },
          ],
          legs: [{ status: 'ok', kind: 'memory', scope: 'project', count: 1 }],
        }),
      ),
    )
    renderApp('/search?q=retries')
    const results = await screen.findByRole('list', { name: 'Results' })
    const memory = await within(results).findByRole('link', { name: /Refund retries/ })
    expect(memory).toHaveTextContent('Retries Refunds retry three times and log retry_count. docs')
    expect(memory).not.toHaveTextContent(/\*\*|##|`|\]\(|onerror/)
    expect(within(memory).getByText('three').tagName).toBe('STRONG')
    expect(within(memory).getByText('retry_count').tagName).toBe('CODE')
    // No markup reaches the page: no image, no nested link, no heading.
    expect(memory.querySelector('img, a, h2, script')).toBeNull()
    // Code paths are not markdown.
    expect(within(results).getByRole('link', { name: /__init__/ })).toHaveTextContent('Method pkg/__init__.py:3')
  })

  it('reports a refused period', async () => {
    renderApp('/search?q=search&span=custom&since=2026-12-08&until=2026-12-01')
    expect(await screen.findByText('The period starts after it ends.')).toBeInTheDocument()
    expect(screen.getByLabelText('From')).toHaveValue('2026-12-08')
  })

  it('is reachable from the command palette', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/now')
    await screen.findAllByRole('navigation', { name: 'Main' })
    await user.keyboard('{Control>}k{/Control}')
    const dialog = await screen.findByRole('dialog', { name: 'Command palette' })
    await user.type(within(dialog).getByRole('combobox'), 'webhook')
    await user.click(await within(dialog).findByRole('option', { name: 'Search everything for “webhook”' }))
    await waitFor(() => expect(router.state.location.pathname).toBe('/search'))
    expect(router.state.location.search).toBe('?q=webhook')
  })
})
