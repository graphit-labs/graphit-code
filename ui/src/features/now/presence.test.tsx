import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import { presenceRetry } from '@/api/presence'
import { presence } from '@/mocks/presence'
import { renderApp } from '@/test/render'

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
    expect(within(others).getByText('Agents on installation …4X6Y8Z')).toBeInTheDocument()
    expect(within(others).getByRole('link', { name: 'Cap surge pricing per zone' })).toBeInTheDocument()
    expect(within(others).getByText('1 of 3 tasks done')).toBeInTheDocument()
    // An installation online with nothing in progress is listed as such.
    expect(within(others).getByText('Installation …5Y7Z9A').parentElement).toHaveTextContent('is online, with no active session.')
  })

  it('removes a teammate’s work when their installation stops, without a reload', async () => {
    renderApp('/now')
    const live = await screen.findByRole('region', { name: /Working now/ })
    const others = await within(live).findByRole('group', { name: 'Others' })
    expect(await within(others).findByText('Courier ETA estimates')).toBeInTheDocument()

    presence.teammateStops()

    await waitFor(() => expect(within(others).queryByText('Courier ETA estimates')).not.toBeInTheDocument())
    expect(within(others).getByText('Installation …5Y7Z9A')).toBeInTheDocument()
    expect(within(live).getByRole('group', { name: 'You' })).toHaveTextContent('New web UI for graphit-code')

    // An installation whose store fails is still shown as online, with why nothing is listed.
    presence.idleUnreadable()
    expect(await within(others).findByText(/its sessions can't be read right now/)).toBeInTheDocument()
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

  it('is not shown in local mode, where Now lists the local sessions', async () => {
    localStorage.setItem('graphit.mock.mode', 'local')
    renderApp('/now')
    const sessions = await screen.findByRole('region', { name: /Active sessions/ })
    expect(await within(sessions).findByText('New web UI for graphit-code')).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: /Working now/ })).not.toBeInTheDocument()
  })
})
