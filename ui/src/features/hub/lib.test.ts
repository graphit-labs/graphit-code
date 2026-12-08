import { describe, expect, it } from 'vitest'
import type { Listing } from '@/api/hub'
import { commitOf, groupBranches, isBranch, previewFile } from './lib'

const listing = (artifact_type: string, id: string, versions: string[], tags: string[] = [], latest = versions.at(-1) ?? null): Listing => ({
  artifact_type,
  id,
  name: id,
  description: null,
  tags,
  author: 'graphit-indexer',
  latest,
  versions,
  producer: 'P',
  publisher: 'project',
})

describe('indexed branches', () => {
  it('groups both kinds of a branch and keeps other artifacts out', () => {
    const all = [
      listing('ast', 'branch/main', ['aaaaaaaaaaaa', 'bbbbbbbbbbbb'], ['branch:main', 'commit:bbbbbbbbbbbb0123456789012345678901234567']),
      listing('knowledge', 'branch/main', ['aaaaaaaaaaaa', 'bbbbbbbbbbbb']),
      listing('skill', 'branch/notes', ['1']),
      listing('ast', 'tokio', ['1.48.0']),
    ]
    expect(all.map(isBranch)).toEqual([true, true, false, false])
    const [main, ...rest] = groupBranches(all)
    expect(rest).toEqual([])
    expect(main).toMatchObject({ id: 'branch/main', name: 'main', versions: ['bbbbbbbbbbbb', 'aaaaaaaaaaaa'] })
    expect(main!.ast?.artifact_type).toBe('ast')
    expect(main!.knowledge?.artifact_type).toBe('knowledge')
    expect(commitOf(main!, 'bbbbbbbbbbbb')).toBe('bbbbbbbbbbbb0123456789012345678901234567')
    expect(commitOf(main!, 'aaaaaaaaaaaa')).toBeUndefined()
  })

  it('names a branch from its tag, else from its id, and merges snapshots of either kind', () => {
    const [plain, encoded] = groupBranches([
      listing('knowledge', 'branch/x-mzxw6ytboi4dcmrq', ['111111111111', '222222222222', '333333333333'], ['branch:feature/login']),
      listing('ast', 'branch/x-mzxw6ytboi4dcmrq', ['111111111111', '111111111111-2', '222222222222'], ['branch:feature/login']),
      listing('ast', 'branch/develop', ['444444444444']),
    ])
    expect(encoded).toMatchObject({ name: 'feature/login', versions: ['333333333333', '222222222222', '111111111111-2', '111111111111'] })
    expect(plain).toMatchObject({ name: 'develop', versions: ['444444444444'] })
    expect(plain!.knowledge).toBeUndefined()
  })
})

describe('hook names and power manifests', () => {
  it('reads a hook artifact name as its event and runner', async () => {
    const { hookName } = await import('./lib')
    expect(hookName('team/lint.pre-commit.sh')).toEqual({ event: 'pre-commit', runner: 'shell' })
    expect(hookName('review.pre-push.md')).toEqual({ event: 'pre-push', runner: 'agent' })
    for (const bad of ['lint.pre-commit', 'lint.nope.sh', 'pre-commit.sh', '.x.pre-commit.sh', 'x.proc-receive.md', 'x.pre-commit.txt']) {
      expect(hookName(bad)).toBeNull()
    }
    expect(hookName('x.proc-receive.sh')).toEqual({ event: 'proc-receive', runner: 'shell' })
  })

  it('lists a power manifest only when it reads as one', async () => {
    const { powerMembers } = await import('./lib')
    expect(powerMembers('{"v":1,"artifacts":[{"artifact_type":"skill","id":"a","version":"latest","exact":false}]}')).toEqual([
      { artifact_type: 'skill', id: 'a', version: 'latest', exact: false },
    ])
    expect(powerMembers('{"v":2,"artifacts":[]}')).toBeNull()
    expect(powerMembers('not json')).toBeNull()
  })
})

describe('previewFile', () => {
  const read = (state: 'pending' | 'found' | 'missing') => ({ isSuccess: state === 'found', isError: state === 'missing' })

  it('opens an MCP server artifact at server.py and a config-only one at mcp.json', () => {
    expect(previewFile('mcp', 'team/tickets', read('found'))).toBe('server.py')
    expect(previewFile('mcp', 'team/github', read('missing'))).toBe('mcp.json')
    // Undecided while server.py is still being read.
    expect(previewFile('mcp', 'team/tickets', read('pending'))).toBeUndefined()
  })

  it('opens the main file of every other kind', () => {
    expect(previewFile('skill', 'release', read('pending'))).toBe('SKILL.md')
    expect(previewFile('command', 'team/deploy', read('pending'))).toBe('deploy.md')
  })
})
