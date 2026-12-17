import { http, HttpResponse } from 'msw'
import { mockMode } from './control'
import { mockAgent } from './live'
import { data, fail } from './util'

/* A signed-in person's AI keys (crates/graphit-app/src/browser_auth/ai_keys.rs). */

const PROVIDERS = [
  { id: 'anthropic', name: 'Anthropic' },
  { id: 'openai', name: 'OpenAI' },
  { id: 'openrouter', name: 'OpenRouter' },
]
const saved = new Map<string, { hint: string; updated_at: string }>()
let unavailable: string | null = null
let providers = ['anthropic', 'openai']

export function resetAiKeys() {
  saved.clear()
  unavailable = null
  providers = ['anthropic', 'openai']
}
/** Tests: a server that is not set up, or an agent that takes other keys. */
export function setAiKeys(options: { unavailable?: string; providers?: string[] }) {
  unavailable = options.unavailable ?? null
  providers = options.providers ?? providers
}

const view = () =>
  HttpResponse.json({
    agent: { binding: mockAgent().binding, name: mockAgent().name, providers },
    providers: PROVIDERS,
    keys: [...saved].map(([provider, key]) => ({ provider, ...key })),
    unavailable,
  })

export const aiKeyHandlers = [
  http.get('/api/ai-keys', data(() => (mockMode() === 'broker' ? view() : fail(404, 'http_404')))),
  http.put('/api/ai-keys/:provider', async ({ request, params }) => {
    const { key } = (await request.json()) as { key: string }
    if (key.includes(' ')) return fail(400, 'invalid_ai_key', 'not a valid AI key')
    saved.set(String(params.provider), { hint: key.length < 16 ? '' : key.slice(-4), updated_at: new Date().toISOString() })
    return view()
  }),
  http.delete('/api/ai-keys/:provider', ({ params }) => {
    saved.delete(String(params.provider))
    return view()
  }),
]
