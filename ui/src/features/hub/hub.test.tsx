import { beforeEach, describe, expect, it } from 'vitest'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { server } from '@/mocks/node'
import { renderApp } from '@/test/render'

const broker = () => localStorage.setItem('graphit.mock.mode', 'broker')

/** Records the bodies the UI sends to one route. */
function spy(path: string) {
  const bodies: unknown[] = []
  server.events.on('request:start', async ({ request }) => {
    if (new URL(request.url).pathname === path) bodies.push(await request.clone().json())
  })
  return bodies
}

async function openResult(name: RegExp) {
  const results = await screen.findByRole('list', { name: 'Shared artifacts' })
  // The row itself; code indexes and docs also have an "Ask Live search about …" link.
  await userEvent.setup().click((await within(results).findAllByRole('link', { name }))[0]!)
  return screen.findByRole('article', { name: name })
}

describe('Hub: find', () => {
  beforeEach(broker)

  it('searches across every publisher without asking for ids', async () => {
    const user = userEvent.setup()
    renderApp('/hub')
    const results = await screen.findByRole('list', { name: 'Shared artifacts' })
    // Artifacts of three publishers are listed together.
    expect(await within(results).findByRole('link', { name: /Review/ })).toHaveTextContent('platform-team')
    expect(within(results).getByRole('link', { name: /Release checklist/ })).toHaveTextContent('payments')
    expect(within(results).getByRole('link', { name: /Commit style/ })).toBeInTheDocument()

    await user.type(screen.getByRole('searchbox', { name: /Search skills/ }), 'refund')
    await waitFor(() => expect(within(results).queryByRole('link', { name: /Review/ })).not.toBeInTheDocument())
    expect(within(results).getByRole('link', { name: /^Payments handbook/ })).toBeInTheDocument()

    await user.clear(screen.getByRole('searchbox', { name: /Search skills/ }))
    await user.type(screen.getByRole('searchbox', { name: /Search skills/ }), 'zzz')
    await user.click(await screen.findByRole('button', { name: 'Clear search and filters' }))
    const all = await screen.findByRole('list', { name: 'Shared artifacts' })
    expect(await within(all).findByRole('link', { name: /Review/ })).toBeInTheDocument()
  }, 15_000)

  it('reads a published code index straight from the Broker before installing it', async () => {
    const user = userEvent.setup()
    const searches = spy('/api/ast/imported/search')
    renderApp('/hub/catalog')
    const detail = await openResult(/Payments code/)
    expect(within(detail).getByText(/nothing is installed or downloaded/)).toBeInTheDocument()
    await user.type(within(detail).getByRole('searchbox', { name: 'Search symbols and files' }), 'refund')
    await user.click(await within(detail).findByRole('button', { name: /Refund/ }))
    await waitFor(() => expect(within(detail).getByRole('region', { name: 'Refund' })).toHaveTextContent('refunds.Create(id)'))
    expect(searches.at(-1)).toMatchObject({
      source: { id: 'payments-code', version: '2026.11.1', published: { provider: 'organization-broker', producer: '01JH0P1A2B3C4D5E6F7G8H9JKN' } },
    })
    // Installing it for every project is one copyable command.
    expect(within(detail).getByText(/graphit hub install-native --provider organization-broker/)).toBeInTheDocument()
  })

  it('hands a published code index or docs set to Live search without installing it', async () => {
    const user = userEvent.setup()
    const published = '&provider=organization-broker&producer=01JH0P1A2B3C4D5E6F7G8H9JKN'
    renderApp('/hub/catalog')
    const results = await screen.findByRole('list', { name: 'Shared artifacts' })
    // Straight from a result, at its latest version; files such as skills have no Live link.
    expect(await within(results).findByRole('link', { name: 'Ask Live search about Payments code' })).toHaveAttribute('href', `/live?hub=ast%3Apayments-code%402026.11.1${published}`)
    expect(within(results).getByRole('link', { name: 'Ask Live search about Payments handbook' })).toHaveAttribute('href', `/live?hub=knowledge%3Apayments-handbook%403${published}`)
    expect(within(results).queryByRole('link', { name: /Ask Live search about Release checklist/ })).not.toBeInTheDocument()

    // And from the version read in place.
    const detail = await openResult(/Payments handbook/)
    await user.click(within(detail).getByRole('combobox', { name: 'Version' }))
    await user.click(await screen.findByRole('option', { name: '2' }))
    expect(within(detail).getByRole('link', { name: 'Ask with Live search' })).toHaveAttribute('href', `/live?hub=knowledge%3Apayments-handbook%402${published}`)
    expect(within(detail).getByText(/read where it is published/)).toBeInTheDocument()
    await user.click(within(detail).getByRole('link', { name: 'Ask with Live search' }))
    const sources = await screen.findByRole('group', { name: 'Systems to search' })
    expect(within(sources).getByRole('checkbox', { name: /payments-handbook/ })).toBeChecked()
  })

  it('reads published docs and follows links between their pages', async () => {
    const user = userEvent.setup()
    renderApp('/hub/catalog')
    const detail = await openResult(/Payments handbook/)
    const pages = await within(detail).findByRole('list', { name: 'Pages' })
    await user.click(within(pages).getByRole('button', { name: /Retries/ }))
    expect(await within(detail).findByRole('heading', { level: 3, name: 'Retries' })).toBeInTheDocument()
    await user.click(within(detail).getByRole('link', { name: 'refunds' }))
    expect(await within(detail).findByRole('heading', { level: 3, name: 'Refunds' })).toBeInTheDocument()
  })

  it('previews a skill file, then installs it for the chosen agent', async () => {
    const user = userEvent.setup()
    const installs = spy('/api/hub/files/install')
    renderApp('/hub/catalog')
    const detail = await openResult(/Review/)
    await user.click(within(detail).getByRole('button', { name: /Install 1\.0\.0/ }))
    expect(await screen.findByText('Review is ready for Claude Code.')).toBeInTheDocument()
    expect(installs.at(-1)).toMatchObject({
      selection: { transport: 'broker', provider: 'organization-broker', producer: '01JH0P1A2B3C4D5E6F7G8H9JKM', artifact_type: 'command', id: 'review', version: '1.0.0', exact: true },
      scope: { kind: 'project' },
      binding: 'claude',
    })
    expect(await within(detail).findByText('Up to date')).toBeInTheDocument()
    expect(within(detail).getByText('Review the current diff for correctness, then style.')).toBeInTheDocument()
  })

  it('opens an MCP server artifact at its server.py', async () => {
    renderApp('/hub/catalog')
    const detail = await openResult(/Tickets server/)
    // Source is highlighted token by token, so the text is read across elements.
    await waitFor(() => expect(detail).toHaveTextContent('server = MCPServer("tickets")'))
    expect(within(detail).getByRole('textbox', { name: 'File in the package' })).toHaveValue('server.py')
  })

  it('opens a config-only MCP artifact at its mcp.json', async () => {
    renderApp('/hub/catalog')
    const detail = await openResult(/GitHub config/)
    await waitFor(() => expect(detail).toHaveTextContent('"command":"github-mcp"'))
    expect(within(detail).getByRole('textbox', { name: 'File in the package' })).toHaveValue('mcp.json')
  })

  it('says when a file is not in the package', async () => {
    const user = userEvent.setup()
    renderApp('/hub/catalog')
    const detail = await openResult(/Release checklist/)
    expect(await within(detail).findByText('Update the changelog.')).toBeInTheDocument()
    const path = within(detail).getByRole('textbox', { name: 'File in the package' })
    await user.clear(path)
    await user.type(path, 'missing.md{Enter}')
    expect(await within(detail).findByText('There is no missing.md in this package')).toBeInTheDocument()
  })

  it('unpublishes a version of this project with its impact stated', async () => {
    const user = userEvent.setup()
    const calls = spy('/api/hub/unpublish')
    renderApp('/hub/catalog')
    const detail = await openResult(/Commit style/)
    await user.click(within(detail).getByRole('button', { name: /Unpublish/ }))
    await user.click(await screen.findByRole('menuitem', { name: 'Version 2' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Unpublish Commit style 2?' })
    expect(dialog).toHaveTextContent('nobody can find, install or update to it anymore')
    expect(dialog).toHaveTextContent('Projects that already installed it keep working')
    expect(dialog).toHaveTextContent('no latest version until you publish again')
    await user.click(within(dialog).getByRole('button', { name: 'Unpublish' }))
    expect(await screen.findByText('Removed from the catalogue: 2.')).toBeInTheDocument()
    expect(calls.at(-1)).toMatchObject({ producer: '01JC0Z8K3V9Q6T2M4N5P7R8S9A', artifact_type: 'rule', id: 'commit-style', target: { kind: 'version', version: '2' } })
  })
})

describe('Hub: installed', () => {
  beforeEach(broker)

  it('updates everything for one agent and removes with confirmation', async () => {
    const user = userEvent.setup()
    renderApp('/hub/installed')
    const list = await screen.findByRole('list', { name: 'Skills, commands, agents, hooks and powers' })
    expect(within(list).getByText('Release checklist')).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Update all' }))
    await user.click(await screen.findByRole('menuitem', { name: 'Claude Code' }))
    expect(await screen.findByText('1 artifact is up to date')).toBeInTheDocument()
    expect(await within(list).findByText('1.2.0')).toBeInTheDocument()

    await user.click(within(list).getByRole('button', { name: 'More actions for Review' }))
    await user.click(await screen.findByRole('menuitem', { name: 'Remove' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Remove Review?' })
    expect(dialog).toHaveTextContent('Codex stops using it')
    await user.click(within(dialog).getByRole('button', { name: 'Remove' }))
    await waitFor(() => expect(within(list).queryByText('Review')).not.toBeInTheDocument())
  })

  it('updates one artifact to the latest release for its agent', async () => {
    const user = userEvent.setup()
    const updates = spy('/api/hub/files/update')
    renderApp('/hub/installed')
    const list = await screen.findByRole('list', { name: 'Skills, commands, agents, hooks and powers' })
    const row = within(list).getByText('Review').closest('li')!
    await user.click(within(row).getByRole('button', { name: 'Update' }))
    expect(await screen.findByText('Review is at 1.0.0.')).toBeInTheDocument()
    expect(updates.at(-1)).toMatchObject({
      selection: { transport: 'broker', provider: 'organization-broker', producer: '01JH0P1A2B3C4D5E6F7G8H9JKM', artifact_type: 'command', id: 'review', version: 'latest', exact: false },
      scope: { kind: 'project' },
      binding: 'codex',
    })
  })

  it('forgets an artifact after saying its files stay', async () => {
    const user = userEvent.setup()
    renderApp('/hub/installed')
    const list = await screen.findByRole('list', { name: 'Skills, commands, agents, hooks and powers' })
    await user.click(within(list).getByRole('button', { name: 'More actions for Release checklist' }))
    await user.click(await screen.findByRole('menuitem', { name: 'Forget' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Stop managing Release checklist?' })
    expect(dialog).toHaveTextContent('Its files stay where they are')
    await user.click(within(dialog).getByRole('button', { name: 'Forget' }))
    expect(await screen.findByText('No longer managed')).toBeInTheDocument()
  })

  it('shows the machine cache and reads an installed code index', async () => {
    const user = userEvent.setup()
    renderApp('/hub/installed')
    await user.click(await screen.findByRole('radio', { name: 'This machine' }))
    expect(await screen.findByText(/Hub cache, shared by every project/)).toBeInTheDocument()
    const libraries = await screen.findByRole('list', { name: 'Code indexes, docs and languages' })
    // An installed context can also be searched by an agent with Live search.
    expect(within(libraries).getAllByRole('link', { name: 'Ask with Live search' })[0]).toHaveAttribute(
      'href',
      '/live?hub=ast%3Atokio%401.48.0&provider=organization-broker&producer=01JH0P1A2B3C4D5E6F7G8H9JKM',
    )
    await user.click(within(libraries).getAllByRole('button', { name: 'Read code' })[0]!)
    const sheet = await screen.findByRole('dialog', { name: 'tokio' })
    await user.type(within(sheet).getByRole('searchbox', { name: 'Search symbols and files' }), 'retry')
    expect(await within(sheet).findByRole('button', { name: /RetryCharge/ })).toBeInTheDocument()
  })

  it('says why each artifact stays and what a power installed', async () => {
    renderApp('/hub/installed')
    const list = await screen.findByRole('list', { name: 'Skills, commands, agents, hooks and powers' })
    const hook = within(list).getByText('Secrets check').closest('li')!
    expect(within(hook).getByText('Required by the Broker')).toBeInTheDocument()
    expect(within(hook).getByText('Part of team/review-kit')).toBeInTheDocument()
    expect(within(hook).getByText('Runs on its Git event in every checkout')).toBeInTheDocument()
    const members = within(list).getByRole('list', { name: 'What Review kit installs' })
    expect(within(members).getByText('team/secrets.pre-commit.md@1.0.0')).toBeInTheDocument()
  })

  it('names a power that still needs an artifact it cannot remove', async () => {
    server.use(http.post('/api/hub/files/remove', () => HttpResponse.json({ error: { code: 'required_by_power', message: 'the power team/review-kit lists this artifact' } }, { status: 409 })))
    const user = userEvent.setup()
    renderApp('/hub/installed')
    const list = await screen.findByRole('list', { name: 'Skills, commands, agents, hooks and powers' })
    await user.click(within(list).getByRole('button', { name: 'More actions for Secrets check' }))
    await user.click(await screen.findByRole('menuitem', { name: 'Remove' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Remove Secrets check?' })
    await user.click(within(dialog).getByRole('button', { name: 'Remove' }))
    expect(await screen.findByText(/An installed power still lists this artifact/)).toBeInTheDocument()
  })

  it('reports a failed read in words, next to the content', async () => {
    server.use(http.post('/api/hub/installed/native', () => HttpResponse.json({ error: { code: 'authentication_or_permission_denied' } }, { status: 403 })))
    renderApp('/hub/installed')
    expect(await screen.findByText("You don't have permission to do this.")).toBeInTheDocument()
    // The other section still loads.
    expect(await screen.findByRole('list', { name: 'Skills, commands, agents, hooks and powers' })).toBeInTheDocument()
  })
})

describe('Hub: share', () => {
  beforeEach(broker)

  it('publishes a resource maintained in the project', async () => {
    const user = userEvent.setup()
    renderApp('/hub/publish')
    const authored = await screen.findByRole('list', { name: 'Maintained in this project' })
    await user.click(await within(authored).findAllByRole('button', { name: 'Files' }).then((b) => b[0]!))
    expect(await within(authored).findByText('Check both themes, both languages and 360 px.')).toBeInTheDocument()
    await user.click(within(authored).getAllByRole('button', { name: 'Publish' })[0]!)
    const dialog = await screen.findByRole('dialog', { name: 'Publish ui-review' })
    await user.click(within(dialog).getByRole('button', { name: 'Publish' }))
    expect(await within(dialog).findByText('Required.')).toBeInTheDocument()
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), 'UI review')
    await user.type(within(dialog).getByRole('textbox', { name: 'Description' }), 'Before merging UI work.')
    await user.click(within(dialog).getByRole('button', { name: 'Publish' }))
    expect(await screen.findByText('ui-review 1 is published')).toBeInTheDocument()
    const published = await screen.findByRole('list', { name: 'Artifacts this project publishes' })
    expect(await within(published).findByRole('link', { name: /UI review/ })).toBeInTheDocument()

    // The next publication starts from what the catalogue already says, so it isn't lost.
    await user.click(within(authored).getAllByRole('button', { name: 'Publish' })[0]!)
    const again = await screen.findByRole('dialog', { name: 'Publish ui-review' })
    expect(within(again).getByRole('textbox', { name: 'Name' })).toHaveValue('UI review')
    expect(within(again).getByRole('textbox', { name: 'Description' })).toHaveValue('Before merging UI work.')
  })

  it('publishes a hook file written in the project under an id ending in its name', async () => {
    const user = userEvent.setup()
    const publications = spy('/api/hub/files/publish')
    renderApp('/hub/publish')
    const authored = await screen.findByRole('list', { name: 'Maintained in this project' })
    const row = (await within(authored).findByText('docs.pre-push.md')).closest('li')!
    expect(within(row).getByText('Agent check for pre-push, written in .graphit/hooks')).toBeInTheDocument()
    await user.click(within(row).getByRole('button', { name: 'Publish' }))
    const dialog = await screen.findByRole('dialog', { name: 'Publish docs.pre-push.md' })
    const id = within(dialog).getByRole('textbox', { name: 'Identifier' })
    await user.clear(id)
    await user.type(id, 'team/docs.pre-push.sh')
    await user.type(within(dialog).getByRole('textbox', { name: 'Version' }), '1.0.0')
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), 'Docs check')
    await user.click(within(dialog).getByRole('button', { name: 'Publish' }))
    expect(await within(dialog).findByText(/The id must end in docs.pre-push.md/)).toBeInTheDocument()
    await user.clear(id)
    await user.type(id, 'team/docs.pre-push.md')
    await user.click(within(dialog).getByRole('button', { name: 'Publish' }))
    expect(await screen.findByText('team/docs.pre-push.md 1.0.0 is published')).toBeInTheDocument()
    expect(publications.at(-1)).toMatchObject({ publication: { artifact_type: 'hook', id: 'team/docs.pre-push.md', version: '1.0.0' } })
  })

  it('uploads a package in three steps', async () => {
    const user = userEvent.setup()
    const uploads: FormData[] = []
    server.events.on('request:start', async ({ request }) => {
      if (new URL(request.url).pathname === '/api/hub/upload') uploads.push(await request.clone().formData())
    })
    renderApp('/hub/publish')
    const section = await screen.findByRole('region', { name: 'Upload a package' })
    await user.click(within(section).getByRole('button', { name: 'Describe it' }))
    expect(await within(section).findByText('Choose one .zip file for this kind.')).toBeInTheDocument()
    await user.upload(within(section).getByLabelText('Package file'), new File(['zip'], 'deploy.zip', { type: 'application/zip' }))
    await user.click(within(section).getByRole('button', { name: 'Describe it' }))
    await user.type(within(section).getByRole('textbox', { name: 'Identifier' }), 'deploy')
    await user.type(within(section).getByRole('textbox', { name: 'Version' }), 'latest')
    await user.type(within(section).getByRole('textbox', { name: 'Name' }), 'Deploy')
    await user.click(within(section).getByRole('button', { name: 'Review' }))
    expect(await within(section).findByText(/Use a concrete version/)).toBeInTheDocument()
    await user.clear(within(section).getByRole('textbox', { name: 'Version' }))
    await user.type(within(section).getByRole('textbox', { name: 'Version' }), '1.0.0')
    await user.click(within(section).getByRole('button', { name: 'Review' }))
    expect(await within(section).findByText('deploy.zip')).toBeInTheDocument()
    await user.click(within(section).getByRole('button', { name: 'Upload and publish' }))
    expect(await within(section).findByText('deploy 1.0.0 is published')).toBeInTheDocument()
    const metadata = JSON.parse(String(uploads.at(-1)!.get('metadata')))
    expect(metadata).toMatchObject({
      project_id: '01JC0Z8K3V9Q6T2M4N5P7R8S9A',
      publication: { format: 'file', provider: 'organization-broker', artifact_type: 'skill', id: 'deploy', version: '1.0.0', name: 'Deploy', set_latest: true },
    })
  })
})

describe('Hub: indexed branches', () => {
  beforeEach(broker)

  const PROJECT_ID = '01JC0Z8K3V9Q6T2M4N5P7R8S9A'

  it('lists each branch once, pointing at its latest snapshot for code and docs', async () => {
    renderApp('/hub/publish')
    const branches = await screen.findByRole('list', { name: 'Indexed branches' })
    const rows = within(branches).getAllByRole('listitem').filter((li) => li.parentElement === branches)
    // One row per branch, by name; an encoded id component shows the real name from its tag.
    expect(rows.map((row) => row.querySelector('.font-medium')?.textContent)).toEqual(['feature/login', 'main'])
    expect(branches).not.toHaveTextContent('x-mzxw6ytboi4dcmrq')

    const main = within(branches).getByRole('list', { name: 'Latest snapshots of main' })
    expect(within(main).getByRole('link', { name: 'Code index main@a41d27e9c3b8' })).toHaveAttribute(
      'href',
      `/hub/catalog?item=${encodeURIComponent(`${PROJECT_ID}/ast/branch/main`)}`,
    )
    expect(within(main).getByRole('link', { name: 'Docs main@a41d27e9c3b8' })).toBeInTheDocument()
    expect(rows[1]).not.toHaveTextContent('Updating')

    // The docs are published first: until the code index follows, the branch is updating.
    const login = within(branches).getByRole('list', { name: 'Latest snapshots of feature/login' })
    expect(within(login).getByRole('link', { name: 'Docs feature/login@e07b5d3a9f11' })).toBeInTheDocument()
    expect(within(login).getByRole('link', { name: 'Code index feature/login@5c9e1f0d2a73' })).toBeInTheDocument()
    expect(rows[0]).toHaveTextContent('Updating')

    // The other artifacts stay as they were, without the branches.
    const published = screen.getByRole('list', { name: 'Artifacts this project publishes' })
    expect(within(published).getByRole('link', { name: /Commit style/ })).toBeInTheDocument()
    expect(within(published).queryByRole('link', { name: /graphit-code main/ })).not.toBeInTheDocument()
    expect(within(published).getAllByRole('listitem')).toHaveLength(1)
  })

  it('shows older snapshots newest first and makes one the latest for both kinds', async () => {
    const user = userEvent.setup()
    const calls = spy('/api/hub/unpublish')
    renderApp('/hub/publish')
    const branches = await screen.findByRole('list', { name: 'Indexed branches' })
    const main = within(branches).getByRole('list', { name: 'Latest snapshots of main' }).parentElement!
    await user.click(within(main).getByRole('button', { name: 'Snapshots (4)' }))
    const snapshots = within(main).getByRole('list', { name: 'Snapshots of main' })
    const items = within(snapshots).getAllByRole('listitem')
    expect(items.map((li) => li.getAttribute('aria-label'))).toEqual(['main@a41d27e9c3b8', 'main@8c1e0a6b5f92-2', 'main@8c1e0a6b5f92', 'main@3f2a9c1b7d40'])
    // The latest is marked, with the commit it was built from; it can't be made latest again.
    expect(within(items[0]!).getByText('latest')).toBeInTheDocument()
    expect(items[0]).toHaveTextContent('commit a41d27e9c3b8f05e6d7c1b2a39480716e5d4c3b2')
    expect(within(items[0]!).queryByRole('button', { name: 'Make latest' })).not.toBeInTheDocument()
    expect(within(items[1]!).queryByText('latest')).not.toBeInTheDocument()

    await user.click(within(items[1]!).getByRole('button', { name: 'Make latest' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Make main@8c1e0a6b5f92-2 the latest?' })
    expect(dialog).toHaveTextContent('Nothing is unpublished')
    await user.click(within(dialog).getByRole('button', { name: 'Make latest' }))
    expect(await screen.findByText('main@8c1e0a6b5f92-2 is the latest')).toBeInTheDocument()
    // Docs first, then the code index, in the unpublish body shape with a latest target.
    expect(calls).toEqual([
      { provider: 'organization-broker', producer: PROJECT_ID, artifact_type: 'knowledge', id: 'branch/main', target: { kind: 'latest', version: '8c1e0a6b5f92-2' } },
      { provider: 'organization-broker', producer: PROJECT_ID, artifact_type: 'ast', id: 'branch/main', target: { kind: 'latest', version: '8c1e0a6b5f92-2' } },
    ])
    const latest = within(branches).getByRole('list', { name: 'Latest snapshots of main' })
    expect(await within(latest).findByRole('link', { name: 'Code index main@8c1e0a6b5f92-2' })).toBeInTheDocument()
    expect(within(latest).getByRole('link', { name: 'Docs main@8c1e0a6b5f92-2' })).toBeInTheDocument()
  })

  it('marks which kind a snapshot is latest in while a branch is updating', async () => {
    const user = userEvent.setup()
    renderApp('/hub/publish')
    const branches = await screen.findByRole('list', { name: 'Indexed branches' })
    const login = within(branches).getByRole('list', { name: 'Latest snapshots of feature/login' }).parentElement!
    await user.click(within(login).getByRole('button', { name: 'Snapshots (2)' }))
    const items = within(within(login).getByRole('list', { name: 'Snapshots of feature/login' })).getAllByRole('listitem')
    expect(items.map((li) => li.getAttribute('aria-label'))).toEqual(['feature/login@e07b5d3a9f11', 'feature/login@5c9e1f0d2a73'])
    // The new snapshot is only in the docs so far: it can't be made latest for both kinds.
    expect(items[0]).toHaveTextContent('latest in Docs')
    expect(within(items[0]!).queryByRole('button', { name: 'Make latest' })).not.toBeInTheDocument()
    // The previous one is still the code index's latest; making it latest rolls the docs back.
    expect(items[1]).toHaveTextContent('latest in Code index')
    expect(within(items[1]!).getByRole('button', { name: 'Make latest' })).toBeInTheDocument()
  })
})

describe('Hub: availability', () => {
  it('does not exist without a Broker', async () => {
    renderApp('/hub/catalog')
    expect(await screen.findByText("This page doesn't exist")).toBeInTheDocument()
  })
})
