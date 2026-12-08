import { describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { renderApp } from '@/test/render'
import { entities } from '@/mocks/fixtures/ast'
import { symbolPath } from '@/features/code/paths'

describe('Memory', () => {
  it('lists project memories with their markers and opens one', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/memory')
    const list = await screen.findByRole('list', { name: 'Memories' })
    const item = await within(list).findByRole('link', { name: /One cargo build at a time/ })
    expect(item).toHaveTextContent('Mandatory')
    await user.click(item)
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/memory\/project\//))
    expect(await screen.findByRole('heading', { level: 1, name: 'One cargo build at a time' })).toBeInTheDocument()
    // The list's line shows the body too; the opened memory is the other match.
    const body = screen.getAllByText('CARGO_BUILD_JOBS=8').filter((el) => !list.contains(el))
    expect(body).toHaveLength(1)
  })

  it('creates a personal memory', async () => {
    const user = userEvent.setup()
    renderApp('/memory?scope=user')
    await user.click(await screen.findByRole('button', { name: 'New memory' }))
    const dialog = await screen.findByRole('dialog', { name: 'New memory' })
    await user.type(within(dialog).getByRole('textbox', { name: 'Title' }), 'Prefer tabs')
    await user.type(within(dialog).getByRole('textbox', { name: /Text/ }), 'Use tabs in Makefiles.')
    await user.click(within(dialog).getByRole('button', { name: 'Create' }))
    expect(await screen.findByText('Memory created')).toBeInTheDocument()
    expect(await screen.findByRole('heading', { level: 1, name: 'Prefer tabs' })).toBeInTheDocument()
  })

  it('asks before deleting and states that agents stop receiving a mandatory memory', async () => {
    const user = userEvent.setup()
    renderApp('/memory')
    await user.click(await screen.findByRole('link', { name: /One cargo build at a time/ }))
    await user.click(await screen.findByRole('button', { name: 'Delete' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Delete this memory?' })
    expect(dialog).toHaveTextContent(/start of every session/)
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }))
    expect(await screen.findByText('Memory deleted')).toBeInTheDocument()
  })
})

describe('Docs', () => {
  it('groups pages by folder and renders markdown without raw HTML', async () => {
    renderApp('/docs/3XJWHQPDTPZP2TM83D7W7JGCKF')
    const nav = await screen.findByRole('navigation', { name: 'Docs' })
    expect(await within(nav).findByRole('heading', { name: 'guides' })).toBeInTheDocument()
    expect(await screen.findByRole('heading', { level: 1, name: 'Troubleshooting' })).toBeInTheDocument()
    expect(document.querySelector('.markdown script')).toBeNull()
  })

  it('keeps links between pages inside the app', async () => {
    renderApp('/docs/3RKY7HD5DKWXX7WNGNVWM1NNQF')
    const link = await screen.findByRole('link', { name: 'architecture' })
    expect(link).toHaveAttribute('href', '/docs/2XBCSHJT3GBPG7PPW2YH9ND17G')
  })

  it('finds pages by their words', async () => {
    const user = userEvent.setup()
    renderApp('/docs')
    await user.type(await screen.findByRole('searchbox', { name: 'Search docs' }), 'daemon')
    const results = await screen.findByRole('list', { name: 'Search results' })
    expect(await within(results).findByRole('link', { name: /Daemon and web UI/ })).toBeInTheDocument()
  })
})

describe('Status', () => {
  it('shows the daemon, the models with their device, and starts a rescan', async () => {
    const user = userEvent.setup()
    renderApp('/status')
    expect(await screen.findByText('2.0.0-dev')).toBeInTheDocument()
    expect(await screen.findByText(/Last run on Vulkan #0/)).toBeInTheDocument()
    const rescan = (await screen.findAllByRole('button', { name: 'Rescan' }))[0]!
    await waitFor(() => expect(rescan).toBeEnabled())
    await user.click(rescan)
    expect(await screen.findByText('Rescan requested')).toBeInTheDocument()
  })
})

describe('Code', () => {
  it('opens a symbol by its key with callers, calls and impact', async () => {
    const execute = entities.find((e) => e.name === 'execute')!
    renderApp(symbolPath(execute.entity_key, ''))
    expect(await screen.findByRole('heading', { level: 1, name: 'execute' })).toBeInTheDocument()
    const relations = screen.getByRole('complementary', { name: 'Relations' })
    const callers = within(relations).getByRole('heading', { name: 'Callers' }).closest('section')!
    const calls = within(relations).getByRole('heading', { name: 'Calls' }).closest('section')!
    expect(await within(callers).findByRole('link', { name: /handle_request/ })).toBeInTheDocument()
    expect(await within(calls).findByRole('link', { name: /route_operation/ })).toBeInTheDocument()
  })
})

describe('Broker mode', () => {
  it('builds Now from the module reads and shows work read-only', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    renderApp('/now')
    const sessions = await screen.findByRole('region', { name: /Active sessions/ })
    expect(await within(sessions).findAllByRole('link')).not.toHaveLength(0)
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})

describe('Live search', () => {
  it('searches two systems and shows the steps and a cited answer', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/live')
    const sources = await screen.findByRole('group', { name: 'Systems to search' })
    expect(screen.getByRole('textbox', { name: 'Default agent' })).toHaveValue('Claude Code')
    expect(screen.getByRole('combobox', { name: 'Model' })).toHaveTextContent('Agent default')
    await user.click(within(sources).getByRole('checkbox', { name: /graphit-broker/ }))
    await user.type(screen.getByRole('textbox', { name: 'Question' }), 'Why is search hybrid?')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/live\/./))
    expect(await screen.findByRole('heading', { name: 'Why is search hybrid?' })).toBeInTheDocument()
    expect(await screen.findByText(/Claude Code · Agent default/)).toBeInTheDocument()
    expect(await screen.findByText(/Searched code for/)).toBeInTheDocument()
    expect(screen.getByText(/Searched memories for/)).toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'search_entities' })).toHaveAttribute('href', expect.stringMatching(/^\/code\/symbol\/.+\?project=/))
    expect(screen.getByRole('link', { name: 'this memory' })).toHaveAttribute('href', expect.stringMatching(/^\/memory\/project\//))

    await user.click(screen.getByRole('button', { name: 'Close search' }))
    await user.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Close search' }))
    expect(await screen.findByText(/This search is closed/)).toBeInTheDocument()
  })

  it('says why the default agent cannot run and which agents can', async () => {
    localStorage.setItem('graphit.mock.scenario', 'no_agent')
    renderApp('/live')
    expect(await screen.findByText("Zed can't run here")).toBeInTheDocument()
    expect(screen.getByText(/no headless mode Graphit can drive\. Agents that can: Claude Code \(claude\), Codex \(codex\)/)).toBeInTheDocument()
    expect(within(screen.getAllByRole('navigation', { name: 'Main' })[0]!).getByRole('link', { name: 'Live search' })).toBeInTheDocument()
  })

  it('searches Hub contexts in Broker mode with the agent default model', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    const user = userEvent.setup()
    const { router } = renderApp('/live')
    const sources = await screen.findByRole('group', { name: 'Systems to search' })
    expect(screen.getByRole('combobox', { name: 'Model' })).toHaveTextContent('Agent default')
    await user.click(within(sources).getByRole('checkbox', { name: /payments/ }))
    await user.type(screen.getByRole('textbox', { name: 'Question' }), 'Where are refunds retried?')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/live\/./))
    expect(await screen.findByRole('heading', { name: 'Where are refunds retried?' })).toBeInTheDocument()
  })

  it('starts from a Hub release published on a Broker, without installing it', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/live?hub=knowledge:payments%2Fdocs@2026.11.1&provider=company&producer=01KSH1CRFFG8Z74B5ZS78WW808')
    const sources = await screen.findByRole('group', { name: 'Systems to search' })
    const context = within(sources).getByRole('checkbox', { name: /payments\/docs/ })
    expect(context).toBeChecked()
    expect(within(sources).getByText('Published on company · read without installing')).toBeInTheDocument()
    await user.click(within(sources).getByRole('checkbox', { name: /graphit-broker/ }))
    await user.type(screen.getByRole('textbox', { name: 'Question' }), 'How are refunds documented?')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/live\/./))
    expect(await screen.findByRole('heading', { name: 'How are refunds documented?' })).toBeInTheDocument()
  })

  it('offers a published Hub release in Broker mode', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    const user = userEvent.setup()
    const { router } = renderApp('/live?hub=knowledge:billing@2.0.0&provider=company&producer=01KSH1CRFFG8Z74B5ZS78WW808')
    const sources = await screen.findByRole('group', { name: 'Systems to search' })
    expect(within(sources).getByRole('checkbox', { name: /billing/ })).toBeChecked()
    expect(within(sources).getByRole('checkbox', { name: /payments/ })).not.toBeChecked()
    await user.type(screen.getByRole('textbox', { name: 'Question' }), 'Who owns invoices?')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/live\/./))
  })

  it('says when a search ended with a restart', async () => {
    renderApp('/live/missing')
    expect(await screen.findByText('This search has ended')).toBeInTheDocument()
  })
})
