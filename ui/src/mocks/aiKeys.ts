import { http, HttpResponse } from 'msw'
import type { CredentialKind } from '@/api/schemas'
import { mockMode } from './control'
import { mockAgent } from './live'
import { data, fail } from './util'

/* A signed-in person's AI credentials (crates/graphit-app/src/browser_auth/ai_keys.rs). */

type Credential = { provider: string; kind: CredentialKind }
const PROVIDERS = [
  { id: 'anthropic', name: 'Anthropic' },
  { id: 'openai', name: 'OpenAI' },
  { id: 'openrouter', name: 'OpenRouter' },
  { id: 'github', name: 'GitHub Copilot' },
]
const CHOICES = [
  {
    provider: 'anthropic',
    kind: 'api_key',
    agents: ['Claude Code', 'OpenCode'],
  },
  {
    provider: 'anthropic',
    kind: 'subscription_token',
    agents: ['Claude Code'],
  },
  { provider: 'openai', kind: 'api_key', agents: ['OpenAI Codex', 'OpenCode'] },
  { provider: 'openai', kind: 'auth_file', agents: ['OpenAI Codex'] },
  {
    provider: 'github',
    kind: 'subscription_token',
    agents: ['GitHub Copilot'],
  },
]
const DEFAULT: Credential[] = [
  { provider: 'anthropic', kind: 'api_key' },
  { provider: 'anthropic', kind: 'subscription_token' },
  { provider: 'openai', kind: 'api_key' },
]
const saved = new Map<string, { kind: CredentialKind; hint: string; updated_at: string }>()
let unavailable: string | null = null
let accepts = DEFAULT

export function resetAiKeys() {
  saved.clear()
  unavailable = null
  accepts = DEFAULT
}
/** Tests: a server that is not set up, an agent that takes other credentials, or what is saved. */
export function setAiKeys(options: { unavailable?: string; accepts?: Credential[]; saved?: (Credential & { hint: string })[] }) {
  unavailable = options.unavailable ?? null
  accepts = options.accepts ?? accepts
  for (const { provider, kind, hint } of options.saved ?? []) saved.set(provider, { kind, hint, updated_at: new Date().toISOString() })
}

const view = () =>
  HttpResponse.json({
    agent: { binding: mockAgent().binding, name: mockAgent().name, accepts },
    providers: PROVIDERS,
    choices: CHOICES,
    keys: [...saved].map(([provider, key]) => ({ provider, ...key })),
    unavailable,
  })

export const aiKeyHandlers = [
  http.get(
    '/api/ai-keys',
    data(() => (mockMode() === 'broker' ? view() : fail(404, 'http_404'))),
  ),
  http.put('/api/ai-keys/:provider', async ({ request, params }) => {
    const { kind, key } = (await request.json()) as {
      kind: CredentialKind
      key: string
    }
    const provider = String(params.provider)
    if (!CHOICES.some((c) => c.provider === provider && c.kind === kind)) return fail(400, 'invalid_ai_key', 'not a valid credential of that kind')
    if (kind === 'auth_file') {
      try {
        JSON.parse(key)
      } catch {
        return fail(400, 'invalid_ai_key', 'not a valid credential of that kind')
      }
    } else if (/\s/.test(key)) return fail(400, 'invalid_ai_key', 'not a valid credential of that kind')
    const hint = kind === 'auth_file' ? 'a1b2' : key.length < 16 ? '' : key.slice(-4)
    saved.set(provider, { kind, hint, updated_at: new Date().toISOString() })
    return view()
  }),
  http.delete('/api/ai-keys/:provider', ({ params }) => {
    saved.delete(String(params.provider))
    return view()
  }),
]
