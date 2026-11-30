import { DEFAULT_SEARCH, type SearchSettings } from '@/api/queries'
import { storage } from '@/lib/utils'

export const SETTINGS_KEY = 'graphit.code.search'

export function loadSettings(): SearchSettings {
  try {
    return { ...DEFAULT_SEARCH, ...(JSON.parse(storage(SETTINGS_KEY) ?? '{}') as Partial<SearchSettings>) }
  } catch {
    return DEFAULT_SEARCH
  }
}
