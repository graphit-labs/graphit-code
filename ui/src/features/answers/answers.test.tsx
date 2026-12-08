import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http } from 'msw'
import { fail } from '@/mocks/util'
import { server } from '@/mocks/node'
import { FetchEventSource } from '@/test/event-source'
import { renderApp } from '@/test/render'

const RETRIES = '01JH1A2B3C4D5E6F7G8H9JKMNP'

/** Records the bodies the UI sends to one route. */
function spy(path: string) {
  const bodies: unknown[] = []
  server.events.on('request:start', async ({ request }) => {
    if (new URL(request.url).pathname === path && request.method === 'POST') bodies.push(await request.clone().json())
  })
  return bodies
}

/** Selects `text` inside the rendered document and releases the mouse, as a reader would. */
function selectText(document: HTMLElement, text: string) {
  const walker = window.document.createTreeWalker(document, NodeFilter.SHOW_TEXT)
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = node.textContent?.indexOf(text) ?? -1
    if (at < 0) continue
    const range = window.document.createRange()
    range.setStart(node, at)
    range.setEnd(node, at + text.length)
    const selection = window.getSelection()!
    selection.removeAllRanges()
    selection.addRange(range)
    fireEvent.mouseUp(node.parentElement!)
    return
  }
  throw new Error(`"${text}" is not in the document`)
}

async function openAnswer(path: string, title: string) {
  renderApp(path)
  expect(await screen.findByRole('heading', { level: 1, name: title })).toBeInTheDocument()
}

describe('Answers: list', () => {
  it('lists my Answers and the shared ones, and searches them', async () => {
    const user = userEvent.setup()
    renderApp('/answers')
    const mine = await screen.findByRole('list', { name: 'Answers' })
    const retries = await within(mine).findByRole('link', { name: /How are webhook retries scheduled\?/ })
    expect(retries).toHaveTextContent('Live search')
    expect(retries).toHaveTextContent('2 revisions')
    expect(within(mine).getByRole('link', { name: /Why does AST search default to hybrid\?/ })).toHaveTextContent('Saved by Codex')
    expect(within(mine).queryByRole('link', { name: /build gate/ })).not.toBeInTheDocument()

    await user.type(screen.getByRole('searchbox', { name: 'Search Answers' }), 'hybrid')
    await waitFor(() => expect(within(screen.getByRole('list', { name: 'Answers' })).queryByRole('link', { name: /webhook/ })).not.toBeInTheDocument())
    expect(within(screen.getByRole('list', { name: 'Answers' })).getByRole('link', { name: /default to hybrid/ })).toBeInTheDocument()

    await user.clear(screen.getByRole('searchbox', { name: 'Search Answers' }))
    await user.click(screen.getByRole('tab', { name: 'Shared' }))
    const shared = await screen.findByRole('list', { name: 'Answers' })
    expect(await within(shared).findByRole('link', { name: /Where is the build gate configured\?/ })).toBeInTheDocument()
    expect(within(shared).getByRole('link', { name: /How are releases tagged\?/ })).toHaveTextContent('Shared by')
    expect(within(shared).queryByRole('link', { name: /webhook/ })).not.toBeInTheDocument()
  })
})

describe('Answers: view', () => {
  it('renders the document with its source offsets and the conversation that refined it', async () => {
    await openAnswer(`/answers/user/${RETRIES}`, 'How are webhook retries scheduled?')
    const strong = screen.getByText('three times')
    expect(strong.tagName).toBe('STRONG')
    expect(strong).toHaveAttribute('data-src-start')
    expect(strong).toHaveAttribute('data-src-end')
    const thread = screen.getByRole('complementary', { name: 'Conversation' })
    expect(within(thread).getByText('Say when the back-off starts.')).toBeInTheDocument()
    expect(within(thread).getByText('Saved as revision 2.')).toBeInTheDocument()
    expect(within(thread).getByRole('link', { name: 'Open the Live search' })).toHaveAttribute('href', expect.stringMatching(/^\/live\//))
  })

  it('says when an Answer does not exist', async () => {
    renderApp('/answers/user/01JH1ZZZZZZZZZZZZZZZZZZZZZ')
    expect(await screen.findByText('This Answer no longer exists')).toBeInTheDocument()
  })

  it('shows what each revision changed as a word diff', async () => {
    const user = userEvent.setup()
    await openAnswer(`/answers/user/${RETRIES}`, 'How are webhook retries scheduled?')
    await user.click(screen.getByRole('tab', { name: /History/ }))
    const history = await screen.findByRole('list', { name: 'Revisions' })
    const latest = within(history).getByRole('button', { name: /Revision 2/ })
    expect(latest).toHaveAttribute('aria-expanded', 'true')
    expect(latest).toHaveTextContent('Expand')
    expect(within(history).getByText('Say when the back-off starts.')).toBeInTheDocument()
    const added = history.querySelector('ins')
    expect(added).toHaveTextContent(/that starts at 30 seconds/)
    expect(history.querySelector('del')).toBeNull()

    await user.click(within(history).getByRole('button', { name: /Revision 1/ }))
    expect(within(history).getByRole('button', { name: /Revision 1/ })).toHaveAttribute('aria-expanded', 'true')
    expect(within(history).getByRole('button', { name: /Revision 2/ })).toHaveAttribute('aria-expanded', 'false')
    expect(within(history).getByRole('button', { name: /Revision 1/ })).toHaveTextContent('Created')
  })
})

describe('Answers: refine', () => {
  beforeEach(() => vi.stubGlobal('EventSource', FetchEventSource))
  afterEach(() => vi.unstubAllGlobals())

  it('corrects a selected passage and follows the agent to a new revision', async () => {
    const user = userEvent.setup()
    const refines = spy('/api/answers/refine')
    await openAnswer(`/answers/user/${RETRIES}`, 'How are webhook retries scheduled?')
    const document = screen.getByRole('tabpanel', { name: 'Document' })
    selectText(document, 'three times')

    const menu = await screen.findByRole('toolbar', { name: 'Refine the selected passage' })
    expect(within(menu).getAllByRole('button').map((button) => button.textContent)).toEqual(['Correct', 'Clarify', 'Expand', 'Ask'])
    await user.click(within(menu).getByRole('button', { name: 'Correct' }))
    expect(screen.queryByRole('toolbar')).not.toBeInTheDocument()

    const composer = screen.getByRole('form', { name: 'Refine this Answer' })
    expect(composer).toHaveTextContent('three times')
    const instruction = within(composer).getByRole('textbox', { name: 'Instruction' })
    expect(instruction).toHaveFocus()
    await user.type(instruction, 'five times')
    await user.click(within(composer).getByRole('button', { name: 'Send' }))

    // The quote is the markdown source with UTF-8 byte offsets: the title's em dash counts three.
    await waitFor(() => expect(refines).toHaveLength(1))
    const sent = refines[0] as { input: { id: string; intent: string; instruction: string; revision: number; turn_id: string; quote: { text: string; start: number; end: number } } }
    expect(sent.input).toMatchObject({ id: RETRIES, scope: 'user', intent: 'correct', instruction: 'five times', revision: 2, quote: { text: 'three times' } })
    expect(sent.input.turn_id).toMatch(/^[A-Za-z0-9-]+$/)
    expect(sent.input.quote.end - sent.input.quote.start).toBe('three times'.length)

    expect(await screen.findByText('Saved as revision 3')).toBeInTheDocument()
    await waitFor(() => expect(within(screen.getByRole('tabpanel', { name: 'Document' })).getByText('five times')).toBeInTheDocument())
    expect(within(screen.getByRole('tabpanel', { name: 'Document' })).queryByText('three times')).not.toBeInTheDocument()
    expect(within(screen.getByRole('complementary', { name: 'Conversation' })).getByText('Saved as revision 3.')).toBeInTheDocument()
  }, 15_000)

  it('refines the whole Answer when no passage is selected', async () => {
    const user = userEvent.setup()
    const refines = spy('/api/answers/refine')
    await openAnswer(`/answers/user/${RETRIES}`, 'How are webhook retries scheduled?')
    const composer = screen.getByRole('form', { name: 'Refine this Answer' })
    expect(composer).toHaveTextContent('About the whole Answer')
    await user.click(within(composer).getByRole('radio', { name: 'Ask' }))
    await user.type(within(composer).getByRole('textbox', { name: 'Instruction' }), 'Is the limit per endpoint?')
    await user.click(within(composer).getByRole('button', { name: 'Send' }))
    await waitFor(() => expect(refines).toHaveLength(1))
    expect((refines[0] as { input: Record<string, unknown> }).input).not.toHaveProperty('quote')
    expect(await screen.findByText('Saved as revision 3')).toBeInTheDocument()
  }, 15_000)
})

describe('Answers: share, unshare and delete', () => {
  it('shares a personal Answer with the project and opens it there', async () => {
    const user = userEvent.setup()
    await openAnswer(`/answers/user/${RETRIES}`, 'How are webhook retries scheduled?')
    await user.click(screen.getByRole('button', { name: 'Share' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Share with the project?' })
    expect(dialog).toHaveTextContent(/everyone who can read the project sees it/)
    await user.click(within(dialog).getByRole('button', { name: 'Share' }))
    expect(await screen.findByText(/^Shared with /)).toBeInTheDocument()
    await waitFor(() => expect(screen.getByText('Shared with the project')).toBeInTheDocument())
    // Shared by me: I may move it back.
    expect(await screen.findByRole('button', { name: 'Unshare' })).toBeInTheDocument()
  })

  it('says when the Answer changed since it was read and offers to read it again', async () => {
    const user = userEvent.setup()
    server.use(http.post('/api/user-answers/share', () => fail(409, 'answer_changed', 'the Answer changed: read it again')))
    await openAnswer(`/answers/user/${RETRIES}`, 'How are webhook retries scheduled?')
    await user.click(screen.getByRole('button', { name: 'Share' }))
    const dialog = await screen.findByRole('alertdialog')
    await user.click(within(dialog).getByRole('button', { name: 'Share' }))
    expect(await within(dialog).findByText("The Answer wasn't shared")).toBeInTheDocument()
    await user.click(within(dialog).getByRole('button', { name: 'Read it again' }))
    expect(within(dialog).queryByText("The Answer wasn't shared")).not.toBeInTheDocument()
  })

  it('offers to unshare only to the person who shared it', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/answers?tab=shared')
    await user.click(await screen.findByRole('link', { name: /How are releases tagged\?/ }))
    expect(await screen.findByRole('heading', { level: 1, name: 'How are releases tagged?' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Unshare' })).not.toBeInTheDocument()

    await act(() => router.navigate('/answers?tab=shared'))
    await user.click(await screen.findByRole('link', { name: /Where is the build gate configured\?/ }))
    expect(await screen.findByRole('heading', { level: 1, name: 'Where is the build gate configured?' })).toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: 'Unshare' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Move back to your Answers?' })
    await user.click(within(dialog).getByRole('button', { name: 'Unshare' }))
    expect(await screen.findByText('Moved back to your Answers')).toBeInTheDocument()
    expect(await screen.findByText('Only you')).toBeInTheDocument()
  })

  it('deletes an Answer and returns to the list', async () => {
    const user = userEvent.setup()
    const { router } = renderApp(`/answers/user/${RETRIES}`)
    await screen.findByRole('heading', { level: 1, name: 'How are webhook retries scheduled?' })
    await user.click(screen.getByRole('button', { name: 'Delete' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Delete this Answer?' })
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }))
    expect(await screen.findByText('Answer deleted')).toBeInTheDocument()
    await waitFor(() => expect(router.state.location.pathname).toBe('/answers'))
    const mine = await screen.findByRole('list', { name: 'Answers' })
    await waitFor(() => expect(within(mine).queryByRole('link', { name: /webhook/ })).not.toBeInTheDocument())
  })
})

describe('Live search: saved Answers', () => {
  it('links the finished answer to the Answer it was saved as', async () => {
    const user = userEvent.setup()
    const { router } = renderApp('/live')
    await user.type(await screen.findByRole('textbox', { name: 'Question' }), 'How are webhook retries scheduled?')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await waitFor(() => expect(router.state.location.pathname).toMatch(/^\/live\/./))
    const saved = await screen.findByRole('link', { name: 'Saved as Answer' })
    expect(saved).toHaveAttribute('href', expect.stringMatching(/^\/answers\/user\/.+/))
    await user.click(saved)
    expect(await screen.findByRole('heading', { level: 1, name: 'How are webhook retries scheduled?' })).toBeInTheDocument()
  })
})
