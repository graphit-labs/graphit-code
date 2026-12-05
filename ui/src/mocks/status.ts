import { http, HttpResponse } from 'msw'
import { mockScenario } from './control'
import { data, latency } from './util'

/*
 * Status: GET /api/status (daemon and models), per-project index status and run, and Dream.
 */
let running = false

function index() {
  const now = Date.now()
  const done = (minutes: number) => ({ state: 'completed', observed_at: now - minutes * 60_000, last_completed_at: now - minutes * 60_000, last_error: null, generation: 72 })
  return {
    project_id: '01JC0Z8K3V9Q6T2M4N5P7R8S9A',
    project_version: 'simplify',
    accepted: false,
    supervisor_available: true,
    state: running ? 'running' : 'completed',
    corpora: { ast: { state: 'unobserved' }, knowledge: { state: 'published', generation: { version: 3 } } },
    embeddings:
      mockScenario() === 'no_model'
        ? { state: 'no_model', space: null, modules: {} }
        : {
            state: 'reembedding',
            space: { model: 'embeddinggemma-2', revision: 'r1', space_id: '9764a330bf9106bd5ac7911874dad4430bd01fbdc24914a76757ff61bf9abae3', dimensions: 768 },
            modules: {
              ast: { state: 'partial', embedded: 1840, total: 2412 },
              knowledge: { state: 'complete', embedded: 38, total: 38 },
              memory: { state: 'complete', embedded: 112, total: 112 },
              task: { state: 'none', embedded: 0, total: 57 },
            },
          },
    observation: {
      phases: {
        'ast.source_graph': running ? { state: 'running', observed_at: now, last_completed_at: null, last_error: null } : done(12),
        'ast.lexical': done(12),
        'ast.embeddings':
          mockScenario() === 'no_model' ? { state: 'models_unavailable', observed_at: now, last_completed_at: null, last_error: null } : done(11),
        'knowledge.documents_lexical': done(40),
        'knowledge.embeddings': { state: 'failed', observed_at: now - 40 * 60_000, last_completed_at: null, last_error: 'embedding model failed to load' },
      },
      request_sequence: 3,
      completed_request_sequence: running ? 2 : 3,
      running,
      last_batch_error: null,
    },
  }
}

export const statusHandlers = [
  http.get('/api/status', async () => {
    await latency()
    const noModel = mockScenario() === 'no_model'
    return HttpResponse.json({
      daemon: { pid: 41233, state: 'running', version: '2.0.0-dev' },
      models: {
        configured: !noModel,
        // The local provider's models downloading by themselves.
        download: noModel
          ? {
              state: 'downloading',
              models: [
                { model: 'embeddinggemma2', task: 'embedding', state: 'downloading', received_bytes: 312_000_000, total_bytes: 557_950_176 },
                { model: 'bge-reranker-v2-m3', task: 'rerank', state: 'pending', received_bytes: 0, total_bytes: 1_159_774_912 },
              ],
              received_bytes: 312_000_000,
              total_bytes: 1_717_725_088,
              attempts: 0,
            }
          : { state: 'ready', models: [], received_bytes: 0, total_bytes: 0, attempts: 0 },
        slots: noModel
          ? []
          : [
              {
                slot: 'embedding',
                task: 'embedding',
                model: 'embeddinggemma2',
                revision: 'q8_0',
                backend: 'gguf-embeddinggemma2',
                observation: {
                  at: Date.now() - 90_000,
                  model: 'embeddinggemma2',
                  revision: 'q8_0',
                  device: { requested_provider: 'Auto', requested_device_id: 0, provider: 'Vulkan', device_id: 0, fallback_reason: null },
                  error: null,
                },
              },
              { slot: 'rerank', task: 'rerank', model: 'bge-reranker-v2-m3', revision: 'f16', backend: 'gguf-bge-reranker-v2-m3', observation: null },
            ],
      },
    })
  }),
  http.post(
    '/api/index/status',
    data(() => HttpResponse.json(index())),
  ),
  http.post(
    '/api/index/run',
    data(() => {
      running = true
      setTimeout(() => (running = false), 4000)
      return HttpResponse.json({ ...index(), accepted: true })
    }),
  ),
  http.post(
    '/api/dream/status',
    data(() => HttpResponse.json({ enabled: true, worker_attached: false, idle_timeout_seconds: 7200, max_duration_seconds: 600 })),
  ),
]
