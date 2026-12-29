import { beforeEach, describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { renderApp } from '@/test/render'
import { server } from '@/mocks/node'
import i18n from '@/i18n'

const main = () => document.querySelector<HTMLElement>('main')!
const settled = () => waitFor(() => expect(within(main()).queryByRole('status', { name: 'Loading' })).not.toBeInTheDocument())

describe.each([
  ['broker', /Ask your Broker administrator for access/],
  ['local', /Run graphit init in a project's folder/],
])('a %s server without projects', (mode, guidance) => {
  beforeEach(() => {
    localStorage.setItem('graphit.mock.mode', mode)
    localStorage.setItem('graphit.mock.scenario', 'no_projects')
  })

  it('says so in the header, not that loading failed', async () => {
    renderApp('/now')
    const banner = await screen.findByRole('banner')
    await userEvent.click(await within(banner).findByRole('button', { name: 'No project available' }))
    expect(await within(await screen.findByRole('dialog')).findByText(guidance)).toBeInTheDocument()
    expect(screen.queryByText(/Projects didn't load/)).not.toBeInTheDocument()
  })

  it.each(['/now', '/work', '/work/tasks/x', '/code', '/docs', '/search', '/memory', '/memory/project/x', '/answers?tab=shared', '/answers/project/x'])(
    'shows an empty state instead of skeletons at %s',
    async (path) => {
      renderApp(path)
      expect((await within(await screen.findByRole('main')).findAllByText(guidance)).length).toBeGreaterThan(0)
      await settled()
    },
  )

  it('keeps personal memory working', async () => {
    renderApp('/memory?scope=user')
    expect(await screen.findByRole('list', { name: 'Memories' })).toBeInTheDocument()
    expect(within(main()).queryByText('No project available')).not.toBeInTheDocument()
  })
})

describe('without projects', () => {
  beforeEach(() => localStorage.setItem('graphit.mock.scenario', 'no_projects'))

  it('leaves no local page waiting', async () => {
    for (const path of ['/mesh', '/status', '/live']) {
      const { unmount } = renderApp(path)
      expect((await within(await screen.findByRole('main')).findAllByText('No project available')).length).toBeGreaterThan(0)
      await settled()
      unmount()
    }
  })

  it('leaves no Hub section waiting', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    for (const path of ['/hub/installed', '/hub/publish']) {
      const { unmount } = renderApp(path)
      expect(await within(await screen.findByRole('main')).findByText('No project available')).toBeInTheDocument()
      unmount()
    }
  })

  it('is translated', async () => {
    await i18n.changeLanguage('pt-BR')
    renderApp('/now')
    expect(await within(await screen.findByRole('main')).findByText('Nenhum projeto disponível')).toBeInTheDocument()
  })
})

describe('a project list that fails', () => {
  it('is an error with a retry, which recovers', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    server.use(http.post('/api/tasks/contexts', () => HttpResponse.json({ error: { code: 'project_network_failure' } }, { status: 502 }), { once: true }))
    renderApp('/now')
    const alert = await within(await screen.findByRole('main')).findByRole('alert')
    expect(alert).toHaveTextContent("Projects didn't load")
    expect(screen.queryByText('No project available')).not.toBeInTheDocument()
    await userEvent.click(within(alert).getByRole('button', { name: /retry|try again/i }))
    expect(await screen.findByRole('button', { name: /Project: graphit-code/ })).toBeInTheDocument()
  })
})
