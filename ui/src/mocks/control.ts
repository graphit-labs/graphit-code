import { storage, store } from '@/lib/utils'

/*
 * Dev-only switches for reviewing the prototype: which deployment the mock server pretends to
 * be, and which data scenario it serves. Stored in localStorage; changing them reloads the page.
 */
export type MockMode = 'local' | 'broker'
export type MockScenario = 'normal' | 'empty' | 'error' | 'no_model' | 'no_agent' | 'no_projects' | 'large'

export const MOCK_SCENARIOS: MockScenario[] = ['normal', 'empty', 'error', 'no_model', 'no_agent', 'no_projects', 'large']

export function mockMode(): MockMode {
  return storage('graphit.mock.mode') === 'broker' ? 'broker' : 'local'
}

export function mockScenario(): MockScenario {
  const value = storage('graphit.mock.scenario')
  return MOCK_SCENARIOS.includes(value as MockScenario) ? (value as MockScenario) : 'normal'
}

export function setMock(key: 'mode' | 'scenario', value: string) {
  store(`graphit.mock.${key}`, value)
  window.location.reload()
}
