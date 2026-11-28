import { beforeEach, describe, expect, it } from 'vitest'
import { useAppStore } from '@/store/appStore'
import { scopeToProjectVersion } from './client'

describe('scopeToProjectVersion', () => {
  beforeEach(() => useAppStore.setState({ activeProjectDir: '/platform', activeProjectId: 'p1', activeProjectVersion: 'feature/x' }))

  it('adds the selected version to a request that names the active checkout', () => {
    const url = scopeToProjectVersion('/api/tasks?project_dir=%2Fplatform&page_size=20')
    expect(new URL(url, 'http://x').searchParams.get('project_version')).toBe('feature/x')
    expect(new URL(url, 'http://x').searchParams.get('page_size')).toBe('20')
  })

  it('copies a JSON or multipart body scope to the query so the server selects the version first', () => {
    const params = new URL(scopeToProjectVersion('/api/query', JSON.stringify({ cypher: 'RETURN 1', project_dir: '/platform' })), 'http://x').searchParams
    expect(params.get('project_dir')).toBe('/platform')
    expect(params.get('project_version')).toBe('feature/x')
    const form = new FormData()
    form.set('project_dir', '/platform')
    expect(new URL(scopeToProjectVersion('/api/upload', form), 'http://x').searchParams.get('project_version')).toBe('feature/x')
  })

  it('leaves other projects, unscoped requests and explicit versions alone', () => {
    expect(scopeToProjectVersion('/api/tasks?project_dir=%2Fservice')).toBe('/api/tasks?project_dir=%2Fservice')
    expect(scopeToProjectVersion('/api/projects')).toBe('/api/projects')
    expect(scopeToProjectVersion('/api/tasks?project_dir=%2Fplatform&project_version=main')).toBe('/api/tasks?project_dir=%2Fplatform&project_version=main')
    useAppStore.setState({ activeProjectVersion: '' })
    expect(scopeToProjectVersion('/api/tasks?project_dir=%2Fplatform')).toBe('/api/tasks?project_dir=%2Fplatform')
  })
})
