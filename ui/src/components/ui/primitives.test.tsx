import { useState } from 'react'
import { describe, expect, it, vi } from 'vitest'
import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { renderWithProviders } from '@/test/render'
import { Button } from './button'
import { ConfirmDialog } from './confirm-dialog'
import { Segmented, SegmentedItem } from './segmented'
import { ErrorState } from './states'

describe('Button', () => {
  it('defaults to type=button so it never submits a form by accident', () => {
    renderWithProviders(<Button>Save</Button>)
    expect(screen.getByRole('button', { name: 'Save' })).toHaveAttribute('type', 'button')
  })

  it('renders its child element with asChild', () => {
    renderWithProviders(
      <Button asChild variant="primary">
        <a href="/now">Now</a>
      </Button>,
    )
    expect(screen.getByRole('link', { name: 'Now' })).toHaveClass('bg-accent')
  })
})

describe('ConfirmDialog', () => {
  it('states the impact and runs the action only on confirm', async () => {
    const onConfirm = vi.fn()
    function Harness() {
      const [open, setOpen] = useState(true)
      return <ConfirmDialog open={open} onOpenChange={setOpen} title="Cancel this task?" impact="Agents stop picking it up." confirmLabel="Cancel task" onConfirm={onConfirm} />
    }
    renderWithProviders(<Harness />)
    const dialog = screen.getByRole('alertdialog', { name: 'Cancel this task?' })
    expect(dialog).toHaveAccessibleDescription('Agents stop picking it up.')
    await userEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    expect(onConfirm).not.toHaveBeenCalled()
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
  })
})

describe('Segmented', () => {
  it('keeps one option selected', async () => {
    const onChange = vi.fn()
    renderWithProviders(
      <Segmented aria-label="View" value="a" onValueChange={onChange}>
        <SegmentedItem value="a">A</SegmentedItem>
        <SegmentedItem value="b">B</SegmentedItem>
      </Segmented>,
    )
    await userEvent.click(screen.getByRole('radio', { name: 'A' }))
    expect(onChange).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('radio', { name: 'B' }))
    expect(onChange).toHaveBeenCalledWith('b')
  })
})

describe('ErrorState', () => {
  it('shows the message with a retry next to it', async () => {
    const onRetry = vi.fn()
    renderWithProviders(<ErrorState message="Daemon offline" onRetry={onRetry} />)
    expect(screen.getByRole('alert')).toHaveTextContent('Daemon offline')
    await userEvent.click(screen.getByRole('button', { name: 'Retry' }))
    expect(onRetry).toHaveBeenCalledOnce()
  })
})
