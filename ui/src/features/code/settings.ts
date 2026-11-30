import { DEFAULT_SEARCH, type SearchSettings } from '@/api/queries'
import { storage } from '@/lib/utils'

export const SETTINGS_KEY = 'graphit.code.search'

export function loadSettings(): SearchSettings {
  try {
    const saved = JSON.parse(storage(SETTINGS_KEY) ?? '{}') as Partial<SearchSettings>
    const rerank = ['config', 'on', 'off'].includes(String(saved.rerank)) ? saved.rerank : DEFAULT_SEARCH.rerank
    return { ...DEFAULT_SEARCH, ...saved, rerank: rerank! }
  } catch {
    return DEFAULT_SEARCH
  }
}
