import { delay, HttpResponse } from 'msw'
import { mockScenario } from './control'
import { ACTORS, PROJECT } from './fixtures/ids'

/* Helpers shared by the mock handlers. */

export type Body = { selection?: { project_id?: string }; input?: Record<string, unknown> } & Record<string, unknown>

export const fail = (status: number, code: string, message?: string) =>
  HttpResponse.json({ error: message ? { code, message } : { code } }, { status })

export async function latency() {
  if (import.meta.env.MODE === 'test') return
  await delay(250 + Math.random() * 400)
}

export function projectOf(body: Body): string {
  return body.selection?.project_id ?? PROJECT.code
}

async function read(request: Request): Promise<Body> {
  try {
    return (await request.json()) as Body
  } catch {
    return {}
  }
}

/** Wraps a data handler with latency and the dev "error" scenario. */
export function data(handler: (body: Body) => Response | Promise<Response>) {
  return async ({ request }: { request: Request }) => {
    await latency()
    if (request.method === 'POST' && request.headers.get('x-graphit-request') !== 'ui') {
      return fail(403, 'local_origin_required')
    }
    if (mockScenario() === 'error') {
      return fail(503, 'selection_unavailable', 'The daemon could not open the record store for this project.')
    }
    return handler(request.method === 'POST' ? await read(request) : {})
  }
}

export const empty = () => mockScenario() === 'empty'

/** Replies that mention actor ids carry their names, as the daemon does. */
export const withActors = <T extends object>(value: T) => ({ ...value, actors: ACTORS })
