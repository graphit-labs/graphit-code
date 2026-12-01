import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import { presenceRetry } from '@/api/presence'
import { Actor } from '@/components/domain'
import { presence, TEAMMATE_AGENTS } from '@/mocks/presence'
import { renderApp, renderWithProviders } from '@/test/render'

const retry = { ...presenceRetry }

describe('Now in Broker mode: live presence', () => {
  beforeEach(() => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    Object.assign(presenceRetry, { base: 20, max: 40, renew: 10 })
  })
  afterEach(() => {
    Object.assign(presenceRetry, retry)
  })

  it('shows your agents apart from a teammate’s, with progress, current task and next step', async () => {
    renderApp('/now')
    const live = await screen.findByRole('region', { name: /Working now/ })
    expect(await within(live).findByText('Live')).toBeInTheDocument()

    const yours = within(live).getByRole('group', { name: 'You' })
    expect(within(yours).getByRole('link', { name: 'New web UI for graphit-code' })).toBeInTheDocument()
    expect(within(yours).getByText('Your agents')).toBeInTheDocument()
    expect(within(yours).getByText('3 of 6 tasks done')).toBeInTheDocument()
    // The next step comes from the session's latest progress note.
    expect(await within(yours).findByText(/Build the Code screen/)).toBeInTheDocument()

    const others = within(live).getByRole('group', { name: 'Others' })
    expect(within(others).getByRole('link', { name: 'Courier ETA estimates' })).toBeInTheDocument()
    expect(within(others).getByText("Carla's agents")).toBeInTheDocument()
    expect(within(others).getByRole('link', { name: 'Cap surge pricing per zone' })).toBeInTheDocument()
    expect(within(others).getByText('1 of 3 tasks done')).toBeInTheDocument()
    // An installation online with nothing in progress is listed as such.
    expect(within(others).getByText("Dana's installation").parentElement).toHaveTextContent('is online, with no active session.')
    // Every installation reports the shared records; each piece of work is listed once, with
    // the installation whose agents own it, and work of an installation that is gone is not live.
    expect(within(live).getAllByRole('link', { name: 'Courier ETA estimates' })).toHaveLength(1)
    expect(within(yours).queryByText('Courier ETA estimates')).not.toBeInTheDocument()
    expect(within(live).queryByText('Stale warehouse import')).not.toBeInTheDocument()
  })

  it('removes a teammate’s work when their installation stops, without a reload', async () => {
    renderApp('/now')
    const live = await screen.findByRole('region', { name: /Working now/ })
    const others = await within(live).findByRole('group', { name: 'Others' })
    expect(await within(others).findByText('Courier ETA estimates')).toBeInTheDocument()

    presence.teammateStops()

    // Its session is still in progress in the shared store, but nobody is working on it now.
    await waitFor(() => expect(within(live).queryByText('Courier ETA estimates')).not.toBeInTheDocument())
    expect(within(others).getByText("Dana's installation")).toBeInTheDocument()
    expect(within(live).getByRole('group', { name: 'You' })).toHaveTextContent('New web UI for graphit-code')

    // An installation whose store fails is still shown as online, with why nothing is listed.
    presence.idleUnreadable()
    expect(await within(others).findByText(/its sessions can't be read right now/)).toBeInTheDocument()
  })

  it('names a teammate’s agents wherever their records show, not only under Working now', async () => {
    renderApp('/now')
    const live = await screen.findByRole('region', { name: /Working now/ })
    expect(await within(live).findByText("Carla's agents")).toBeInTheDocument()
    // The daemon's actor maps name only this installation's actors; presence names Carla's.
    const { container } = renderWithProviders(<Actor id={TEAMMATE_AGENTS} />)
    expect(container).toHaveTextContent("Carla's agents")
  })

  it('names installations by id when the Broker does not name their people', async () => {
    renderApp('/now')
    const live = await screen.findByRole('region', { name: /Working now/ })
    const others = await within(live).findByRole('group', { name: 'Others' })
    expect(await within(others).findByText("Carla's agents")).toBeInTheDocument()

    presence.olderBroker()

    expect(await within(others).findByText('Agents on installation …4X6Y8Z')).toBeInTheDocument()
    expect(within(others).getByText('Installation …5Y7Z9A').parentElement).toHaveTextContent('is online, with no active session.')
    expect(within(live).getByRole('group', { name: 'You' })).toHaveTextContent('Your agents')
  })

  it('says it is reconnecting when the stream fails, then goes live again', async () => {
    presence.failNext(2)
    renderApp('/now')
    const live = await screen.findByRole('region', { name: /Working now/ })
    expect(await within(live).findByText('Reconnecting…')).toBeInTheDocument()
    expect(await within(live).findByText('Live')).toBeInTheDocument()
    expect(within(live).getByText('Courier ETA estimates')).toBeInTheDocument()

    // A stream the server ends (token renewal) reconnects on its own.
    presence.endStreams()
    expect(await within(live).findByText('Live')).toBeInTheDocument()
    expect(within(live).getByText('Courier ETA estimates')).toBeInTheDocument()
  })

  it('shows each active session’s latest progress note on its card', async () => {
    renderApp('/now')
    const sessions = await screen.findByRole('region', { name: /Active sessions/ })
    expect(await within(sessions).findByText(/Build the Code screen/)).toBeInTheDocument()
    expect(within(sessions).queryByText('No progress reported yet.')).not.toBeInTheDocument()
  })

  it('is not shown in local mode, where Now lists the local sessions', async () => {
    localStorage.setItem('graphit.mock.mode', 'local')
    renderApp('/now')
    const sessions = await screen.findByRole('region', { name: /Active sessions/ })
    expect(await within(sessions).findByText('New web UI for graphit-code')).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: /Working now/ })).not.toBeInTheDocument()
  })
})
