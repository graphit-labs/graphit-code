import { describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { renderApp } from '@/test/render'
import i18n from '@/i18n'

describe('App shell', () => {
  it('shows the local-mode areas and hides Hub', async () => {
    renderApp('/now')
    const nav = screen.getAllByRole('navigation', { name: 'Main' })[0]!
    for (const area of ['Now', 'Work', 'Code', 'Memory', 'Docs', 'Status']) {
      expect(await within(nav).findByRole('link', { name: area })).toBeInTheDocument()
    }
    expect(within(nav).queryByRole('link', { name: 'Hub' })).not.toBeInTheDocument()
    expect(within(nav).getByRole('link', { name: 'Now' })).toHaveAttribute('aria-current', 'page')
  })

  it('shows Hub when the server runs behind a Broker', async () => {
    localStorage.setItem('graphit.mock.mode', 'broker')
    renderApp('/now')
    const nav = screen.getAllByRole('navigation', { name: 'Main' })[0]!
    expect(await within(nav).findByRole('link', { name: 'Hub' })).toBeInTheDocument()
  })

  it('opens the command palette with Ctrl+K and navigates to an area', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/now')
    await screen.findAllByRole('link', { name: 'Work' })
    await user.keyboard('{Control>}k{/Control}')
    const dialog = await screen.findByRole('dialog', { name: 'Command palette' })
    await user.type(within(dialog).getByRole('combobox'), 'work')
    await user.keyboard('{Enter}')
    await waitFor(() => expect(router.state.location.pathname).toBe('/work'))
  })

  it('switches the interface to Brazilian Portuguese', async () => {
    renderApp('/now')
    await screen.findAllByRole('link', { name: 'Work' })
    await i18n.changeLanguage('pt-BR')
    expect(await screen.findAllByRole('link', { name: 'Trabalho' })).not.toHaveLength(0)
    expect(document.documentElement.lang).toBe('pt-BR')
  })

  it('shows the current project in the switcher', async () => {
    renderApp('/now')
    expect(await screen.findByRole('button', { name: /Project: graphit-code/ })).toBeInTheDocument()
  })
})
