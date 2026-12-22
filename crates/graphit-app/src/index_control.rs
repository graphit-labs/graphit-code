//! Observations and administrative hints for the existing project supervisor, never a scheduler.
use graphit_daemon::supervisor::{ProjectRescanHandle, SupervisionKey};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    io,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Default, Serialize)]
pub(crate) struct Phase {
    pub state: String,
    pub observed_at: Option<u128>,
    pub last_completed_at: Option<u128>,
    pub last_error: Option<String>,
    pub generation: Option<u64>,
}
#[derive(Clone, Default, Serialize)]
pub(crate) struct Observation {
    pub phases: BTreeMap<String, Phase>,
    pub request_sequence: u64,
    pub completed_request_sequence: u64,
    pub running: bool,
    pub last_batch_error: Option<String>,
}
#[derive(Default)]
struct State {
    handles: Vec<ProjectRescanHandle>,
    observations: HashMap<SupervisionKey, Observation>,
}
#[derive(Default)]
pub(crate) struct IndexControl {
    state: Mutex<State>,
    pub changed: tokio::sync::Notify,
    /// The automatic download of the local provider's models.
    pub local_models: crate::local_model_downloads::Status,
}
pub(crate) struct BatchObservation {
    control: Arc<IndexControl>,
    key: SupervisionKey,
    ticket: u64,
    rescan: bool,
    finished: bool,
}
impl BatchObservation {
    pub fn finish(mut self) {
        self.finished = true;
    }
}
impl Drop for BatchObservation {
    fn drop(&mut self) {
        crate::usage::record(
            crate::usage::Category::Project,
            "index",
            if self.rescan { "full" } else { "incremental" },
            crate::usage::Outcome::of(self.finished),
            Some((&self.key.id.to_string(), &self.key.version)),
            None,
        );
        if let Ok(mut data) = self.control.state.lock() {
            let value = data.observations.entry(self.key.clone()).or_default();
            value.running = false;
            value.completed_request_sequence = value.completed_request_sequence.max(self.ticket);
            value.last_batch_error = (!self.finished).then(|| {
                "Producer batch interrupted before normal completion; inspect phase errors and supervisor availability".to_owned()
            });
            if let Some(error) = &value.last_batch_error {
                for phase in value
                    .phases
                    .values_mut()
                    .filter(|phase| phase.state == "running")
                {
                    phase.state = "failed".to_owned();
                    phase.observed_at = now();
                    phase.last_error = Some(error.clone());
                }
            }
        }
        self.control.changed.notify_waiters();
    }
}
fn now() -> Option<u128> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|v| v.as_millis())
}
impl IndexControl {
    pub fn attach(&self, handles: Arc<[ProjectRescanHandle]>) -> io::Result<()> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("index observations poisoned"))?
            .handles = handles.to_vec();
        Ok(())
    }
    pub fn observe(
        &self,
        key: &SupervisionKey,
        phase: &str,
        state: &str,
        generation: Option<u64>,
        error: Option<String>,
    ) {
        if let Ok(mut data) = self.state.lock() {
            let value = data
                .observations
                .entry(key.clone())
                .or_default()
                .phases
                .entry(phase.to_owned())
                .or_default();
            value.state = state.to_owned();
            value.observed_at = now();
            if state == "completed" {
                value.last_completed_at = value.observed_at;
            }
            value.last_error = error;
            value.generation = generation;
        }
        self.changed.notify_waiters();
    }
    pub fn snapshot(&self, key: &SupervisionKey) -> io::Result<Observation> {
        Ok(self
            .state
            .lock()
            .map_err(|_| io::Error::other("index observations poisoned"))?
            .observations
            .get(key)
            .cloned()
            .unwrap_or_default())
    }
    pub fn available(&self, key: &SupervisionKey) -> bool {
        self.state.lock().is_ok_and(|state| {
            state
                .handles
                .iter()
                .any(|handle| handle.key() == key && handle.is_available())
        })
    }
    pub fn request(&self, key: &SupervisionKey) -> io::Result<Option<u64>> {
        let mut data = self
            .state
            .lock()
            .map_err(|_| io::Error::other("index observations poisoned"))?;
        let Some(handle) = data
            .handles
            .iter()
            .find(|handle| handle.key() == key)
            .cloned()
        else {
            return Ok(None);
        };
        // The existing Notify coalesces requests. Sequence is observation correlation,
        // not a new job, execution owner, queue or completion guarantee.
        if !handle.request_rescan() {
            return Ok(None);
        }
        let value = data.observations.entry(key.clone()).or_default();
        value.request_sequence = value
            .request_sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("index request sequence overflow"))?;
        self.changed.notify_waiters();
        Ok(Some(value.request_sequence))
    }
    pub fn batch(self: &Arc<Self>, key: &SupervisionKey, rescan: bool) -> BatchObservation {
        let ticket = self.begin_batch(key, rescan);
        BatchObservation {
            control: Arc::clone(self),
            key: key.clone(),
            ticket,
            rescan,
            finished: false,
        }
    }
    pub fn begin_batch(&self, key: &SupervisionKey, rescan: bool) -> u64 {
        let ticket = if let Ok(mut data) = self.state.lock() {
            let value = data.observations.entry(key.clone()).or_default();
            value.running = true;
            if rescan { value.request_sequence } else { 0 }
        } else {
            0
        };
        self.changed.notify_waiters();
        ticket
    }
    #[cfg(all(test, target_os = "linux"))]
    pub fn end_batch(&self, key: &SupervisionKey, ticket: u64) {
        if let Ok(mut data) = self.state.lock() {
            let value = data.observations.entry(key.clone()).or_default();
            value.running = false;
            value.completed_request_sequence = value.completed_request_sequence.max(ticket);
        }
        self.changed.notify_waiters();
    }
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum IndexModule {
    Ast,
    Knowledge,
}
impl IndexModule {
    fn name(self) -> &'static str {
        match self {
            Self::Ast => "ast",
            Self::Knowledge => "knowledge",
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
    #[serde(default)]
    pub wait_ms: u64,
    pub module: Option<IndexModule>,
}
/// The installation's embedding space and, per module the caller may read, how much of the
/// project has vectors in it. After sign-in, sign-out or a provider switch the background
/// services re-embed what is in another space; `state` is `reembedding` until they finish.
/// Observations never fail the status: an unreadable module reports `unobserved`.
async fn embedding_status(
    resources: Option<&crate::foreground_memory_jobs::MemoryJobResources>,
    caller: &graphit_auth::Principal,
    original: &graphit_hub::policy::RequestContext<'_>,
    policy: &crate::task_server::TaskPolicy,
) -> serde_json::Value {
    use graphit_auth::Permission;
    use graphit_core::{embedding_coverage::EmbeddingCoverage, module_settings::Module};
    use serde_json::json;
    let Some(resources) = resources else {
        return json!({"state":"no_model","space":null,"modules":{}});
    };
    let cancellation = graphit_core::file_lock::Cancellation::default();
    let metadata = match crate::foreground_memory_jobs::background_embedding_request(
        &resources.policy,
        original.snapshot(),
        &cancellation,
    ) {
        Ok(request) => resources.metadata(&request).await,
        Err(error) => Err(error.into()),
    };
    let metadata = match metadata {
        Ok(metadata) => metadata,
        // The provider serves no embeddings (a Broker without the service): no vectors.
        Err(crate::embedding_service::EmbeddingServiceError::Unavailable) => {
            return json!({"state":"no_model","space":null,"modules":{},
                "reason":"no_embeddings_service"});
        }
        Err(error) => {
            return json!({"state":"no_model","space":null,"modules":{},
                "reason":format!("{:?}", error.kind())});
        }
    };
    let space = json!({"model":metadata.model,"revision":metadata.revision,
        "space_id":hex::encode(metadata.vector_id),"dimensions":metadata.dimensions});
    let observed = |value: Option<EmbeddingCoverage>| match value {
        Some(coverage) => json!(coverage),
        None => json!({"state":"no_corpus"}),
    };
    let unobserved = || json!({"state":"unobserved"});
    let mut modules = serde_json::Map::new();
    let mut incomplete = false;
    let mut note = |name: &str, value: Option<Option<EmbeddingCoverage>>| {
        incomplete |= matches!(value, Some(Some(coverage)) if coverage.incomplete());
        modules.insert(name.to_owned(), value.map_or_else(unobserved, &observed));
    };
    let dimensions = u32::try_from(metadata.dimensions)
        .ok()
        .and_then(std::num::NonZeroU32::new);
    if caller.has(Permission::Read(Module::Memory))
        && let Some(dimensions) = dimensions
    {
        let coverage = match (
            graphit_records::memory_store::MemoryEmbeddingIdentity::new(
                metadata.vector_id,
                dimensions,
                graphit_records::memory_store::MEMORY_DOCUMENT_RECIPE.into(),
            ),
            crate::foreground_memory::limits(policy),
        ) {
            (Ok(identity), Ok(limits)) => {
                graphit_records::memory_store::NativeMemoryStore::embedding_coverage(
                    original.snapshot(),
                    caller,
                    identity,
                    limits,
                )
                .await
                .ok()
            }
            _ => None,
        };
        note("memory", coverage);
    }
    if caller.has(Permission::Read(Module::Task))
        && let Some(dimensions) = dimensions
    {
        let coverage = match graphit_records::task_store::TaskEmbeddingIdentity::new(
            metadata.vector_id,
            dimensions,
            graphit_records::task_store::TASK_DOCUMENT_RECIPE.into(),
        ) {
            Ok(identity) => graphit_records::task_store::NativeTaskStore::embedding_coverage(
                original.snapshot(),
                caller,
                &identity,
                policy.read,
            )
            .await
            .ok(),
            Err(_) => None,
        };
        note("task", coverage);
    }
    if caller.has(Permission::Read(Module::Knowledge)) {
        let coverage = match crate::foreground_knowledge::limits(policy) {
            Ok(limits) => crate::knowledge_semantic::knowledge_coverage(
                original.snapshot(),
                caller,
                &metadata,
                limits,
            )
            .await
            .ok(),
            Err(_) => None,
        };
        note("knowledge", coverage);
    }
    if caller.has(Permission::Read(Module::Ast))
        && let Ok(project) = caller.project()
    {
        let coverage = match crate::ast_semantic::native_nn_model(&metadata) {
            Ok(model) => ast_coverage(resources, project, &model, original)
                .await
                .ok(),
            Err(_) => None,
        };
        note("ast", coverage);
    }
    json!({"state":if incomplete {"reembedding"} else {"complete"},"space":space,"modules":modules})
}

async fn ast_coverage(
    resources: &crate::foreground_memory_jobs::MemoryJobResources,
    project: graphit_auth::ProjectSelection<'_>,
    model: &graphit_ast::native_nn::NativeNnModel<'_>,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> io::Result<Option<graphit_core::embedding_coverage::EmbeddingCoverage>> {
    use graphit_ast::native_nn_index_locator::{NativeNnIndexPresence, open_local_native_nn_index};
    let corpus = match open_local_native_nn_index(
        resources.auth.installation(),
        project,
        original.snapshot(),
    )
    .await
    .map_err(io::Error::other)?
    {
        NativeNnIndexPresence::Absent => return Ok(None),
        NativeNnIndexPresence::Available(corpus) => corpus,
    };
    let snapshot = corpus
        .snapshot(original.snapshot())
        .map_err(io::Error::other)?
        .clone();
    let search = graphit_ast::entity_search::EntitySearch::from_corpus(
        snapshot,
        Arc::clone(original.snapshot()),
    )?;
    search.coverage(model).await.map(Some)
}

/// `caller` is already in the PROJECT of `key`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn query(
    control: &Arc<IndexControl>,
    key: &SupervisionKey,
    run: bool,
    input: Query,
    caller: &graphit_auth::Principal,
    original: &graphit_hub::policy::RequestContext<'_>,
    policy: &crate::task_server::TaskPolicy,
    resources: Option<&crate::foreground_memory_jobs::MemoryJobResources>,
) -> Result<serde_json::Value, serde_json::Value> {
    use graphit_auth::Permission;
    use graphit_core::module_settings::Module;
    use serde_json::json;
    let error = |code| json!({"code":code});
    if input.wait_ms > policy.timeout.as_millis().min(u128::from(u64::MAX)) as u64
        || (!run && input.wait_ms != 0)
    {
        return Err(error("invalid_arguments"));
    }
    if (run && !caller.has(Permission::Configure)) || caller.project().is_err() {
        return Err(error("authentication_or_permission_denied"));
    }
    let mut admitted = Vec::new();
    for (name, module) in [("ast", Module::Ast), ("knowledge", Module::Knowledge)] {
        if input.module.is_some_and(|selected| selected.name() != name) {
            continue;
        }
        if caller.has(Permission::Read(module)) {
            admitted.push(name);
        }
    }
    if admitted.is_empty() {
        return Err(error("authentication_or_permission_denied"));
    }
    let accepted = if run {
        Some(
            control
                .request(key)
                .map_err(|_| error("index_control_unavailable"))?
                .ok_or_else(|| error("supervisor_unavailable"))?,
        )
    } else {
        None
    };
    let timed_out = if let Some(ticket) = accepted.filter(|_| input.wait_ms > 0) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(input.wait_ms);
        loop {
            let notified = control.changed.notified();
            if control
                .snapshot(key)
                .map_err(|_| error("index_control_unavailable"))?
                .completed_request_sequence
                >= ticket
            {
                break false;
            }
            tokio::select! {()=notified=>{},()=original.cancellation().cancelled()=>return Err(error("request_cancelled_or_expired")),()=tokio::time::sleep_until(deadline.into())=>break true,}
        }
    } else {
        false
    };
    let mut observed = control
        .snapshot(key)
        .map_err(|_| error("index_control_unavailable"))?;
    observed.phases.retain(|phase, _| {
        admitted
            .iter()
            .any(|module| phase.starts_with(&format!("{module}.")))
    });
    let mut corpora = serde_json::Map::new();
    for name in &admitted {
        let absent = if *name == "knowledge" {
            let read = graphit_data::knowledge_index::read_native_knowledge_heads(
                original.snapshot(),
                caller,
                graphit_data::knowledge_index::KnowledgeHeadReadLimits {
                    max_slug_bytes: std::num::NonZeroUsize::new(policy.content.max_scalar_bytes)
                        .ok_or_else(|| error("invalid_policy"))?,
                    batch_rows: policy.read.batch_rows,
                },
            )
            .await
            .map_err(|_| error("corpus_observation_failed"))?;
            match read {
                graphit_data::knowledge_index::KnowledgeHeadRead::NoCorpus => {
                    corpora.insert((*name).to_owned(), json!({"state":"no_corpus"}));
                    true
                }
                graphit_data::knowledge_index::KnowledgeHeadRead::Published {
                    generation,
                    heads,
                } => {
                    corpora.insert((*name).to_owned(),json!({"state":if heads.is_empty(){"published_empty"}else{"published"},"generation":generation}));
                    false
                }
            }
        } else {
            corpora.insert((*name).to_owned(), json!({"state":"unobserved"}));
            false
        };
        for phase in if *name == "ast" {
            &["ast.source_graph", "ast.lexical", "ast.embeddings"][..]
        } else {
            &["knowledge.documents_lexical", "knowledge.embeddings"][..]
        } {
            observed
                .phases
                .entry((*phase).to_owned())
                .or_insert_with(|| Phase {
                    state: if absent { "no_corpus" } else { "unobserved" }.to_owned(),
                    ..Phase::default()
                });
        }
    }
    original
        .check()
        .map_err(|_| error("request_cancelled_or_expired"))?;
    let mut embeddings = embedding_status(resources, caller, original, policy).await;
    // The local provider's models are still downloading: no vectors yet, text matching meanwhile.
    if let Some(local) = control.local_models.report() {
        if embeddings["state"] == "no_model" && control.local_models.downloading() {
            embeddings["reason"] = json!("downloading_local_models");
        }
        embeddings["local_models"] = local;
    }
    original
        .check()
        .map_err(|_| error("request_cancelled_or_expired"))?;
    let processed = accepted.is_some_and(|ticket| observed.completed_request_sequence >= ticket);
    let failed = observed.last_batch_error.is_some()
        || observed
            .phases
            .values()
            .any(|phase| phase.state == "failed");
    Ok(
        json!({"project_id":key.id,"project_version":key.version,"accepted":accepted.is_some(),"request_sequence":accepted,"processed":processed,"timed_out":timed_out,"outcome":if !processed{"observed"}else if failed{"failed"}else{"processed"},"supervisor_available":control.available(key),"requested_module":input.module,"scheduled_scope":"project","path_requests_supported":false,"state":if observed.running{"running"}else if observed.request_sequence>observed.completed_request_sequence{"pending"}else if failed{"failed"}else if observed.phases.values().all(|phase|phase.state=="no_corpus"){"no_corpus"}else if observed.phases.values().any(|phase|phase.state=="completed"){"completed"}else{"unobserved"},"corpora":corpora,"embeddings":embeddings,"observation":observed}),
    )
}
