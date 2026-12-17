import { beforeEach, describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { renderApp } from '@/test/render'
import { setAiKeys } from '@/mocks/aiKeys'

async function open(user: ReturnType<typeof userEvent.setup>) {
  renderApp('/now')
  await user.click(await screen.findByRole('button', { name: 'Account' }))
  await user.click(await screen.findByRole('menuitem', { name: 'AI keys' }))
  return screen.findByRole('dialog', { name: 'Your AI keys' })
}

describe('AI keys', () => {
  beforeEach(() => localStorage.setItem('graphit.mock.mode', 'broker'))

  it('saves a key that then wins over the server, shows only its end, and removes it', async () => {
    const user = userEvent.setup()
    const dialog = await open(user)
    expect(await within(dialog).findByText(/uses this server's key/)).toBeInTheDocument()
    const field = within(dialog).getByLabelText('Key')
    expect(field).toHaveAttribute('type', 'password')
    await user.type(field, 'sk-ant-0123456789-wxyz')
    await user.click(within(dialog).getByRole('button', { name: 'Save key' }))
    expect(await within(dialog).findByText('…wxyz')).toBeInTheDocument()
    expect(within(dialog).getByText(/runs with your Anthropic key/)).toBeInTheDocument()
    expect(field).toHaveValue('')
    expect(within(dialog).getByRole('button', { name: 'Replace key' })).toBeInTheDocument()
    await user.click(within(dialog).getByRole('button', { name: 'Remove the Anthropic key' }))
    await waitFor(() => expect(within(dialog).queryByText('…wxyz')).not.toBeInTheDocument())
  })

  it('says why a key was refused and keeps what was typed', async () => {
    const user = userEvent.setup()
    const dialog = await open(user)
    await user.type(await within(dialog).findByLabelText('Key'), 'two words')
    await user.click(within(dialog).getByRole('button', { name: 'Save key' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent("That doesn't look like an API key")
    expect(within(dialog).getByLabelText('Key')).toHaveValue('two words')
  })

  it('explains a server that cannot keep keys instead of offering the form', async () => {
    setAiKeys({ unavailable: 'ai_keys_server_not_allowed' })
    const dialog = await open(userEvent.setup())
    expect(await within(dialog).findByText(/ai_keys/)).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('Key')).not.toBeInTheDocument()
  })

  it('says when the agent cannot take a personal key', async () => {
    setAiKeys({ providers: [] })
    const dialog = await open(userEvent.setup())
    expect(await within(dialog).findByText(/can't run with a personal key/)).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('Key')).not.toBeInTheDocument()
  })

  it('is not offered in local mode', async () => {
    localStorage.setItem('graphit.mock.mode', 'local')
    const user = userEvent.setup()
    renderApp('/now')
    await user.click(await screen.findByRole('button', { name: 'Account' }))
    expect(await screen.findByText('This computer')).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: 'AI keys' })).not.toBeInTheDocument()
  })
})
