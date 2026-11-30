import { describe, expect, it } from 'vitest'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { renderApp } from '@/test/render'
import { tasks } from '@/mocks/fixtures/tasks'

const codeTask = tasks.find((t) => t.title.startsWith('Code screen'))!

describe('Work', () => {
  it('flags a task and confirms with a toast', async () => {
    const user = userEvent.setup()
    renderApp(`/work/tasks/${codeTask.id}`)
    const flag = await screen.findByRole('button', { name: 'Flag', pressed: false })
    await user.click(flag)
    expect(await screen.findByText('Flagged for attention')).toBeInTheDocument()
    expect(await screen.findByRole('button', { name: 'Flagged', pressed: true })).toBeInTheDocument()
  })

  it('asks before cancelling a task and states the impact', async () => {
    const user = userEvent.setup()
    renderApp(`/work/tasks/${codeTask.id}`)
    // Radix menus open from the keyboard in jsdom (no PointerEvent support).
    ;(await screen.findByRole('button', { name: /Status: In progress/ })).focus()
    await user.keyboard('{Enter}')
    await user.click(await screen.findByRole('menuitemradio', { name: 'Cancelled' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Cancel this task?' })
    expect(dialog).toHaveTextContent(/no longer counts toward the session's progress/)
    await user.click(within(dialog).getByRole('button', { name: 'Cancel task' }))
    expect(await screen.findByText('Marked as Cancelled')).toBeInTheDocument()
  })

  it('adds a decision note that appears in the activity', async () => {
    const user = userEvent.setup()
    renderApp(`/work/tasks/${codeTask.id}`)
    await user.click(await screen.findByRole('radio', { name: 'Decision' }))
    await user.type(screen.getByRole('textbox', { name: 'Note' }), 'Keep impact two hops deep.')
    await user.click(screen.getByRole('button', { name: 'Add note' }))
    expect(await screen.findByText(/Note added/)).toBeInTheDocument()
    expect(await screen.findByText('Keep impact two hops deep.')).toBeInTheDocument()
  })
})
