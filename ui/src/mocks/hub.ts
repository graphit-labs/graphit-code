import { http, HttpResponse } from 'msw'
import { data, fail } from './util'

/*
 * Broker-mode Hub: installed libraries and FILE artifacts, and the remote catalogue, in the
 * shapes of browser_auth/hub_* (status, entries/artifacts, offsets and cursors).
 */
const display = (name: string, description: string, tags: string[] = []) => ({ name, description, tags })

const libraries = [
  { artifact_type: 'ast', id: 'tokio', version: '1.48.0', producer: '01JH0P1A2B3C4D5E6F7G8H9JKM', target: 'global_native', origin: 'HubCache', provider: 'company', alias: null, entry_name: null, display: display('tokio', 'Code graph of the tokio runtime', ['rust']) },
  { artifact_type: 'knowledge', id: 'payments-handbook', version: '3', producer: '01JH0P1A2B3C4D5E6F7G8H9JKN', target: 'global_native', origin: 'HubCache', provider: 'company', alias: null, entry_name: null, display: display('Payments handbook', 'How payments are retried and refunded') },
  { artifact_type: 'language', id: 'cobol', version: '0.4.1', producer: '01JH0P1A2B3C4D5E6F7G8H9JKP', target: 'global_native', origin: 'Resources', provider: null, alias: null, entry_name: null, display: null },
]

let files = [
  { artifact_type: 'skill', id: 'release-checklist', version: '1.2.0', producer: '01JH0P1A2B3C4D5E6F7G8H9JKN', target: { kind: 'native_binding', binding: 'claude' }, source_origin: 'HubCache', origin: { transport: 'broker', provider: 'company' }, alias: null, entry_name: null, display: display('Release checklist', 'Steps to cut a release', ['release']) },
  { artifact_type: 'command', id: 'review', version: '0.9.0', producer: '01JH0P1A2B3C4D5E6F7G8H9JKM', target: { kind: 'native_binding', binding: 'codex' }, source_origin: 'HubCache', origin: { transport: 'broker', provider: 'company' }, alias: null, entry_name: null, display: display('Review', 'Review the current diff') },
]

const publishers = [
  { id: '01JH0P1A2B3C4D5E6F7G8H9JKM', name: 'platform-team' },
  { id: '01JH0P1A2B3C4D5E6F7G8H9JKN', name: 'payments' },
]

const catalog: Record<string, unknown[]> = {
  '01JH0P1A2B3C4D5E6F7G8H9JKM': [
    { artifact_type: 'command', id: 'review', name: 'Review', description: 'Review the current diff', tags: ['git'], author: 'platform-team', latest: '1.0.0', versions: ['1.0.0', '0.9.0'] },
    { artifact_type: 'ast', id: 'tokio', name: 'tokio', description: 'Code graph of the tokio runtime', tags: ['rust'], author: null, latest: '1.48.0', versions: ['1.48.0'] },
  ],
  '01JH0P1A2B3C4D5E6F7G8H9JKN': [
    { artifact_type: 'skill', id: 'release-checklist', name: 'Release checklist', description: 'Steps to cut a release', tags: ['release'], author: 'payments', latest: '1.2.0', versions: ['1.2.0'] },
    { artifact_type: 'knowledge', id: 'payments-handbook', name: 'Payments handbook', description: 'How payments are retried and refunded', tags: [], author: 'payments', latest: '3', versions: ['3', '2'] },
  ],
}

export function resetHub() {
  files = files.slice(0, 2)
}

export const hubHandlers = [
  http.post(
    '/api/hub/installed/native',
    data(() => HttpResponse.json({ scope: 'global_installation', entries: libraries, next_offset: null })),
  ),
  http.post(
    '/api/hub/installed/files',
    data((body) => HttpResponse.json({ status: 'ok', scope: body.scope, entries: files, next_offset: null })),
  ),
  http.post(
    '/api/hub/remote/projects',
    data((body) => {
      const prefix = String(body.name_prefix ?? '').toLowerCase()
      return HttpResponse.json({ status: 'ok', projects: publishers.filter((p) => p.name.startsWith(prefix)), next_cursor: null })
    }),
  ),
  http.post(
    '/api/hub/remote/search',
    data((body) => HttpResponse.json({ status: 'ok', producer: body.producer, artifacts: catalog[String(body.producer)] ?? [], next_cursor: null })),
  ),
  http.post(
    '/api/hub/files/install',
    data((body) => {
      const selection = body.selection as { producer: string; artifact_type: string; id: string }
      const entry = (catalog[selection.producer] as Array<{ id: string; latest: string; name: string; description: string }> | undefined)?.find((a) => a.id === selection.id)
      if (!entry) return fail(404, 'installation_or_release_not_found')
      files = [
        ...files,
        { artifact_type: selection.artifact_type, id: entry.id, version: entry.latest, producer: selection.producer, target: { kind: 'native_binding', binding: String(body.binding) }, source_origin: 'HubCache', origin: { transport: 'broker', provider: 'company' }, alias: null, entry_name: null, display: display(entry.name, entry.description) },
      ]
      return HttpResponse.json({ status: 'ok', operation: 'install', scope: body.scope, artifact_type: selection.artifact_type, id: entry.id, version: entry.latest, producer: selection.producer, binding: body.binding })
    }),
  ),
  ...(['update', 'remove'] as const).map((operation) =>
    http.post(
      `/api/hub/files/${operation}`,
      data((body) => {
        if (operation === 'remove') files = files.filter((f) => f.id !== body.id)
        return HttpResponse.json({ status: 'ok', operation, scope: body.scope, artifact_type: body.artifact_type, id: body.id, version: body.version ?? '1.0.0', binding: body.binding })
      }),
    ),
  ),
]
