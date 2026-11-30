import { describe, expect, it } from 'vitest'
import { citationRoute } from './links'

describe('citation links', () => {
  it('opens each kind of record in its area, in the cited project', () => {
    expect(citationRoute('graphit:symbol/P1/k1:abc')).toBe('/code/symbol/k1%3Aabc?project=P1')
    expect(citationRoute('graphit:file/P1/src/pay.go#L12')).toBe('/code?q=pay.go&project=P1')
    expect(citationRoute('graphit:doc/P1/SLUG')).toBe('/docs/SLUG?project=P1')
    expect(citationRoute('graphit:memory/P1/M1')).toBe('/memory/project/M1?project=P1')
    expect(citationRoute('graphit:memory/user/M2')).toBe('/memory/user/M2')
    expect(citationRoute('graphit:task/P1/T1')).toBe('/work/tasks/T1?project=P1')
    expect(citationRoute('graphit:session/P1/S1')).toBe('/work/sessions/S1?project=P1')
  })
  it('leaves other links alone', () => {
    expect(citationRoute('https://example.com')).toBeNull()
    expect(citationRoute('graphit:unknown/P1/x')).toBeNull()
  })
})
