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
    expect(await within(dialog).findByText(/uses this server's credential/)).toBeInTheDocument()
    expect(within(dialog).getByText(/console\.anthropic\.com/)).toBeInTheDocument()
    const field = within(dialog).getByLabelText('API key')
    expect(field).toHaveAttribute('type', 'password')
    await user.type(field, 'sk-ant-0123456789-wxyz')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    expect(await within(dialog).findByText('…wxyz')).toBeInTheDocument()
    expect(within(dialog).getByText(/runs with your Anthropic API key/)).toBeInTheDocument()
    expect(field).toHaveValue('')
    expect(within(dialog).getByRole('button', { name: 'Replace' })).toBeInTheDocument()
    await user.click(
      within(dialog).getByRole('button', {
        name: 'Remove the Anthropic credential',
      }),
    )
    await waitFor(() => expect(within(dialog).queryByText('…wxyz')).not.toBeInTheDocument())
  })

  it('takes a subscription token with how to make it and the terms that apply', async () => {
    const user = userEvent.setup()
    const dialog = await open(user)
    await user.click(await within(dialog).findByRole('combobox', { name: 'Kind' }))
    await user.click(await screen.findByRole('option', { name: 'subscription token' }))
    expect(within(dialog).getByText(/claude setup-token/)).toBeInTheDocument()
    expect(within(dialog).getByText(/Anthropic's terms apply/)).toBeInTheDocument()
    expect(within(dialog).getByText('Used by: Claude Code.')).toBeInTheDocument()
    await user.type(within(dialog).getByLabelText('Token'), 'sk-ant-oat01-0123456789-tokn')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    expect(await within(dialog).findByText(/runs with your Anthropic subscription token/)).toBeInTheDocument()
    expect(within(dialog).getByText('…tokn')).toBeInTheDocument()
  })

  it('takes a login file as text and shows only its fingerprint', async () => {
    setAiKeys({ accepts: [{ provider: 'openai', kind: 'auth_file' }] })
    const user = userEvent.setup()
    const dialog = await open(user)
    expect(await within(dialog).findByText(/codex login/)).toBeInTheDocument()
    const field = within(dialog).getByLabelText('Login file')
    expect(field.tagName).toBe('TEXTAREA')
    await user.click(field)
    await user.paste('{\n  "tokens": {"refresh_token": "rt-secret"}\n}')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    expect(await within(dialog).findByText('…a1b2')).toBeInTheDocument()
    expect(within(dialog).getByRole('list', { name: 'Saved credentials' })).toHaveTextContent('login file')
  })

  it('warns that runs stop when the agent cannot use what was saved', async () => {
    setAiKeys({ accepts: [{ provider: 'openai', kind: 'api_key' }], saved: [{ provider: 'anthropic', kind: 'subscription_token', hint: 'tokn' }] })
    const dialog = await open(userEvent.setup())
    expect(await within(dialog).findByRole('alert')).toHaveTextContent("can't use the credentials you saved")
    expect(within(dialog).getByText("can't use it", { exact: false })).toBeInTheDocument()
    expect(within(dialog).getByText('subscription token')).toBeInTheDocument()
  })

  it('says why a key was refused and keeps what was typed', async () => {
    const user = userEvent.setup()
    const dialog = await open(user)
    await user.type(await within(dialog).findByLabelText('API key'), 'two words')
    await user.click(within(dialog).getByRole('button', { name: 'Save' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent("That doesn't look like a credential of this kind")
    expect(within(dialog).getByLabelText('API key')).toHaveValue('two words')
  })

  it('explains a server that cannot keep keys instead of offering the form', async () => {
    setAiKeys({ unavailable: 'ai_keys_server_not_allowed' })
    const dialog = await open(userEvent.setup())
    expect(await within(dialog).findByText(/ai_keys/)).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('API key')).not.toBeInTheDocument()
  })

  it('says when the agent cannot take a personal credential', async () => {
    setAiKeys({ accepts: [] })
    const dialog = await open(userEvent.setup())
    expect(await within(dialog).findByText(/documents no way to run headless/)).toBeInTheDocument()
    expect(within(dialog).queryByLabelText('API key')).not.toBeInTheDocument()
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
