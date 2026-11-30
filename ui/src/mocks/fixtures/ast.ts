import type { Entity } from '@/api/schemas'

/*
 * A small slice of the graphit-code index: three source files, the entities in them, and the
 * CALLS edges between those entities. Shapes follow /api/ast/search (entity_search.rs),
 * /api/ast/source (source_inspection.rs) and /api/ast/neighborhood (graph_server.rs).
 */

export const files: Record<string, string> = {
  'crates/graphit-app/src/source_server/local_ui.rs': `use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::Value;

use crate::graph_server::search::search_entities;
use crate::task_server::browser::local::snapshot;

/// Requests from the bundled UI must carry the marker header and a same-origin Origin.
fn allowed(headers: &HeaderMap, origin: &str) -> bool {
    let marked = headers
        .get("x-graphit-request")
        .is_some_and(|value| value == "ui");
    let same_origin = headers
        .get("origin")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == origin);
    marked && same_origin
}

/// Entry point for every POST under /api.
pub async fn execute(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if !allowed(&headers, &state.origin) {
        return Err(ApiError::forbidden("local_origin_required"));
    }
    let operation = state.operation()?;
    route_operation(&state, &operation, body).await
}

/// Maps "<module>/<operation>" to the handler that owns it.
async fn route_operation(
    state: &AppState,
    operation: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match operation {
        "ast/search" => search_entities(state, body).await,
        "now/web/snapshot" => snapshot(state, body).await,
        "tasks/catalogue" | "tasks/search" => state.tasks().find(body).await,
        "tasks/get" | "tasks/session" => state.tasks().get(body).await,
        _ => Err(ApiError::not_found("unknown_operation")),
    }
}

/// Serves the UI shell and routes API calls.
pub async fn handle_request(state: AppState, request: Request) -> Response {
    if request.uri().path().starts_with("/api/") {
        return execute_request(state, request).await;
    }
    serve_index(&state)
}
`,
  'crates/graphit-ast/src/entity_search.rs': `use crate::embedding::{embed_query, Embedder};
use crate::rerank::rerank;

pub struct SearchInput {
    pub query: String,
    pub mode: Mode,
    pub k: usize,
    pub metric: Metric,
    pub rerank: bool,
}

/// Finds entities by name and meaning. Hybrid mode falls back to text
/// matches when the embedding model is unavailable.
pub async fn search_entities(state: &AppState, input: SearchInput) -> SearchResult {
    let lexical = state.index().fts(&input.query, input.k * 4)?;
    let vector = match embed_query(state.embedder(), &input.query).await {
        Ok(vector) => Some(state.index().nearest(&vector, input.k * 4, input.metric)?),
        Err(status) if input.mode == Mode::Hybrid => {
            return Ok(SearchResult::fallback(lexical, status));
        }
        Err(status) => return Ok(SearchResult::unavailable(status)),
    };
    let mut merged = fuse(lexical, vector, input.k);
    if input.rerank {
        merged = rerank(state.reranker(), &input.query, merged).await?;
    }
    Ok(SearchResult::available(input.mode, merged))
}

/// Reciprocal-rank fusion of the lexical and vector lists.
fn fuse(lexical: Vec<Hit>, vector: Option<Vec<Hit>>, k: usize) -> Vec<Hit> {
    let mut scores = HashMap::new();
    for (rank, hit) in lexical.iter().enumerate() {
        *scores.entry(hit.key.clone()).or_insert(0.0) += 1.0 / (60.0 + rank as f64);
    }
    for (rank, hit) in vector.iter().flatten().enumerate() {
        *scores.entry(hit.key.clone()).or_insert(0.0) += 1.0 / (60.0 + rank as f64);
    }
    let mut hits: Vec<_> = scores.into_iter().collect();
    hits.sort_by(|a, b| b.1.total_cmp(&a.1));
    hits.truncate(k);
    hits.into_iter().map(Hit::from).collect()
}
`,
  'crates/graphit-ast/src/rerank.rs': `use crate::model::CrossEncoder;

/// Re-scores the top hits with the cross-encoder and sorts them by the new score.
pub async fn rerank(model: &CrossEncoder, query: &str, hits: Vec<Hit>) -> Result<Vec<Hit>> {
    let pairs: Vec<_> = hits.iter().map(|hit| (query, hit.text())).collect();
    let scores = model.score(&pairs).await?;
    let mut scored: Vec<_> = hits.into_iter().zip(scores).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(scored
        .into_iter()
        .enumerate()
        .map(|(rank, (hit, score))| hit.with_rerank(score, rank + 1))
        .collect())
}
`,
  'crates/graphit-daemon/src/project_now.rs': `/// Builds the Now snapshot: active sessions and tasks, recent memories and knowledge.
pub async fn snapshot(state: &AppState, body: Value) -> Result<Json<Value>, ApiError> {
    let selection = Selection::require_all(&body)?;
    let records = state.records(&selection)?;
    let sessions = records.sessions().filter(active).take(LIMIT).collect();
    let tasks = records.tasks().filter(active).take(LIMIT).collect();
    let memories = records.memories().recent(LIMIT);
    let knowledge = records.knowledge().recent(LIMIT);
    Ok(Json(Snapshot::new(selection, sessions, tasks, memories, knowledge).into()))
}

/// A record is active when an owner is working on it.
fn active(record: &Record) -> bool {
    record.status == Status::InProgress && record.owner.is_some()
}
`,
  'ui/src/api/client.ts': `import type { z } from 'zod'

/** Every daemon operation is a JSON POST marked as a UI request. */
export async function request<T>(path: string, body: unknown, schema: z.ZodType<T>): Promise<T> {
  const response = await fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Graphit-Request': 'ui' },
    body: JSON.stringify(body ?? {}),
  })
  if (!response.ok) {
    throw await toApiError(response)
  }
  return schema.parse(await response.json())
}

async function toApiError(response: Response): Promise<Error> {
  const body = await response.json().catch(() => undefined)
  return new Error(body?.error?.message ?? body?.error?.code ?? response.statusText)
}
`,
}

function language(path: string) {
  return path.endsWith('.ts') ? 'typescript' : 'rust'
}

function entity(name: string, kind: string, path: string, start: number, end: number): Entity {
  return {
    entity_key: `${kind === 'Struct' ? 'struct' : 'fn'}:${path}#${name}`,
    uid: `u-${name}`,
    name,
    kind,
    path,
    language: language(path),
    extent_status: 'Exact',
    start_line: start,
    end_line: end,
  }
}

const LOCAL_UI = 'crates/graphit-app/src/source_server/local_ui.rs'
const SEARCH = 'crates/graphit-ast/src/entity_search.rs'

export const entities: Entity[] = [
  entity('allowed', 'Function', LOCAL_UI, 9, 19),
  entity('execute', 'Function', LOCAL_UI, 21, 32),
  entity('route_operation', 'Function', LOCAL_UI, 34, 47),
  entity('handle_request', 'Function', LOCAL_UI, 49, 55),
  entity('SearchInput', 'Struct', SEARCH, 4, 10),
  entity('search_entities', 'Function', SEARCH, 12, 28),
  entity('fuse', 'Function', SEARCH, 30, 43),
  entity('rerank', 'Function', 'crates/graphit-ast/src/rerank.rs', 3, 14),
  entity('snapshot', 'Function', 'crates/graphit-daemon/src/project_now.rs', 1, 10),
  entity('active', 'Function', 'crates/graphit-daemon/src/project_now.rs', 12, 15),
  entity('request', 'Function', 'ui/src/api/client.ts', 3, 14),
  entity('toApiError', 'Function', 'ui/src/api/client.ts', 16, 19),
]

/** [caller, callee] pairs by entity name. */
export const calls: Array<[string, string]> = [
  ['handle_request', 'execute'],
  ['execute', 'allowed'],
  ['execute', 'route_operation'],
  ['route_operation', 'search_entities'],
  ['route_operation', 'snapshot'],
  ['search_entities', 'fuse'],
  ['search_entities', 'rerank'],
  ['snapshot', 'active'],
  ['request', 'toApiError'],
]
