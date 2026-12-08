//! Answers on every surface: one typed request, one executor and one failure mapping for the
//! agent tools (Root, Role, Live), the CLI, the local UI and the Broker UI.
//!
//! A request names a scope (the caller's private USER Answers or the selected project's shared
//! ones) and one operation. Each surface supplies an [`Admission`]: the caller in its USER
//! scope and in the project, admitted only when an operation needs it.
use crate::{foreground_memory_jobs::MemoryJobResources, task_server::TaskPolicy};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use graphit_auth::{
    AuthError, Permission, Principal, ProjectSelection, RoleIssuer, authorize,
    broker::project_access::{BrokerProjectAccess, BrokerProjectError},
};
use graphit_core::{
    artifact_store::PublicationScope, module_settings::Module, version_context::VersionContext,
};
use graphit_hub::policy::RequestContext;
use graphit_records::{
    answer_store::{
        Answer, AnswerEdit, AnswerGetOptions, AnswerHit, AnswerId, AnswerPage, AnswerScope,
        AnswerSearch, AnswerShareFilter, AnswerStoreError, AnswerSummary, EditAnswer,
        NativeAnswerStore, NativeUserAnswerStore, NewAnswer,
        model::{AnswerOrigin, AnswerQuote},
    },
    corpus::ANSWER_DOCUMENT_RECIPE,
    memory_store::{
        AuthoredReference, MemoryReference, MemoryStoreError, MemoryStoreReadLimits,
        MemoryStoreWriteLimits, resolve_authored_references,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::num::{NonZeroU64, NonZeroUsize};

/// Default and largest page or search size.
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
/// Characters of the document a search hit carries.
const SNIPPET_CHARS: usize = 320;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    /// The caller's private Answers.
    #[default]
    User,
    /// The selected project version's shared Answers.
    Project,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Fts,
    Semantic,
    /// Lexical and semantic ranks fused; lexical only when no embedding model serves the caller.
    #[default]
    Hybrid,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Page {
    pub limit: Option<NonZeroUsize>,
    pub offset: Option<usize>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Get {
    pub id: AnswerId,
    #[serde(default)]
    pub history: bool,
    #[serde(default)]
    pub thread: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub id: AnswerId,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Search {
    pub text: String,
    pub mode: Option<Mode>,
    pub limit: Option<NonZeroUsize>,
}
/// A passage of the current document. Without offsets, its text must occur exactly once.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Quote {
    pub text: String,
    pub start: Option<u64>,
    pub end: Option<u64>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Replacement {
    pub quote: Quote,
    pub text: String,
}
/// Create (no `id`: `question` and `document`) or update (`id`: the whole `document`, one
/// `replacement`, or only `references`). `revision` is the revision the caller read; omitted,
/// the current one.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Save {
    pub id: Option<AnswerId>,
    pub question: Option<String>,
    pub document: Option<String>,
    pub title: Option<String>,
    pub replacement: Option<Replacement>,
    pub revision: Option<NonZeroU64>,
    pub note: Option<String>,
    pub references: Option<Vec<AuthoredReference>>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    pub id: AnswerId,
    pub revision: Option<NonZeroU64>,
}
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ShareState {
    #[default]
    All,
    Private,
    Shared,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Shares {
    pub state: Option<ShareState>,
    pub limit: Option<NonZeroUsize>,
    pub offset: Option<usize>,
}

/// One Answer operation. Its name on the wire is `answer_<operation>`.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Query {
    List(Page),
    Get(Get),
    History(Record),
    Search(Search),
    Save(Box<Save>),
    Delete(Change),
    /// A USER Answer into the selected project.
    Share(Change),
    /// A shared Answer back into its sharer's USER scope.
    Unshare(Change),
    /// The caller's USER Answers with their share state and the project's shared Answers.
    Shares(Shares),
}
impl Query {
    /// The typed query of operation `answer_<name>` (or `user_answer_<name>`).
    pub(crate) fn parse(operation: &str, input: Value) -> Result<Self, &'static str> {
        let name = operation
            .strip_prefix("user_answer_")
            .or_else(|| operation.strip_prefix("answer_"))
            .ok_or("unknown_operation")?;
        let input = match input {
            Value::Null => json!({}),
            input => input,
        };
        let parsed = match name {
            "list" => serde_json::from_value(input).map(Self::List),
            "get" => serde_json::from_value(input).map(Self::Get),
            "history" => serde_json::from_value(input).map(Self::History),
            "search" => serde_json::from_value(input).map(Self::Search),
            "save" => serde_json::from_value(input).map(|save| Self::Save(Box::new(save))),
            "delete" => serde_json::from_value(input).map(Self::Delete),
            "share" => serde_json::from_value(input).map(Self::Share),
            "unshare" => serde_json::from_value(input).map(Self::Unshare),
            "shares" => serde_json::from_value(input).map(Self::Shares),
            _ => return Err("unknown_operation"),
        };
        parsed.map_err(|_| "invalid_arguments")
    }
    /// Whether the operation changes an Answer.
    pub(crate) fn writes(&self) -> bool {
        matches!(
            self,
            Self::Save(_) | Self::Delete(_) | Self::Share(_) | Self::Unshare(_)
        )
    }
}

/// A failed Answer operation: an HTTP status, a stable code and a safe message.
#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: Option<String>,
}
impl Failure {
    pub(crate) fn new(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code,
            message: None,
        }
    }
    pub(crate) fn with(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
    pub(crate) fn invalid(message: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_arguments").with(message)
    }
    pub(crate) fn body(&self) -> Value {
        match &self.message {
            Some(message) => json!({"error":{"code":self.code,"message":message}}),
            None => json!({"error":{"code":self.code}}),
        }
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}
impl From<AuthError> for Failure {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::Request => {
                Self::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")
            }
            _ => Self::new(StatusCode::FORBIDDEN, "authentication_or_permission_denied"),
        }
    }
}
impl From<BrokerProjectError> for Failure {
    fn from(error: BrokerProjectError) -> Self {
        let (status, code) = match error {
            BrokerProjectError::Authentication(_) => {
                (StatusCode::UNAUTHORIZED, "invalid_web_identity")
            }
            BrokerProjectError::Denied | BrokerProjectError::Authority(_) => {
                (StatusCode::FORBIDDEN, "project_access_denied")
            }
            BrokerProjectError::Network(_) => (StatusCode::BAD_GATEWAY, "project_network_failure"),
            BrokerProjectError::InvalidResponse => {
                (StatusCode::BAD_GATEWAY, "invalid_project_response")
            }
            BrokerProjectError::Http(_) => (StatusCode::BAD_GATEWAY, "project_backend_failure"),
        };
        Self::new(status, code)
    }
}
impl From<MemoryStoreError> for Failure {
    fn from(error: MemoryStoreError) -> Self {
        AnswerStoreError::from(error).into()
    }
}
impl From<AnswerStoreError> for Failure {
    fn from(error: AnswerStoreError) -> Self {
        use AnswerStoreError as E;
        match error {
            E::NotFound => Self::new(StatusCode::NOT_FOUND, "answer_not_found"),
            E::RevisionConflict { expected, actual } => {
                Self::new(StatusCode::CONFLICT, "answer_changed").with(format!(
                    "the Answer is at revision {actual}, not {expected}: read it again"
                ))
            }
            E::QuoteMismatch => Self::new(StatusCode::CONFLICT, "answer_changed")
                .with("the quoted passage no longer matches the Answer: read it again"),
            E::NotSharer => Self::new(StatusCode::FORBIDDEN, "not_sharer")
                .with("only the user who shared this Answer may unshare it"),
            E::Conflict => Self::new(StatusCode::CONFLICT, "answer_conflict")
                .with("another Answer with this id already exists"),
            E::Invalid(reason) => Self::invalid(reason),
            E::Limit(reason) => {
                Self::new(StatusCode::PAYLOAD_TOO_LARGE, "answer_limit").with(reason)
            }
            E::Store(error) => store_failure(error),
        }
    }
}
fn store_failure(error: MemoryStoreError) -> Failure {
    use MemoryStoreError as E;
    match error {
        E::Auth(error) => error.into(),
        E::Request(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::Interrupted | std::io::ErrorKind::TimedOut
            ) =>
        {
            Failure::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")
        }
        // The Broker serves no Answer storage for this installation yet.
        E::Request(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, "answer_module_unavailable")
        }
        E::WrongAdmission => Failure::new(StatusCode::FORBIDDEN, "wrong_admission"),
        E::LexicalIndexUnavailable(_) => {
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, "lexical_index_unavailable")
        }
        E::Json(error) if error.io_error_kind() == Some(std::io::ErrorKind::FileTooLarge) => {
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "response_limit")
        }
        E::Confirmed { cause, .. }
        | E::UserConfirmed { cause, .. }
        | E::IndexConfirmed { cause, .. }
        | E::UserIndexConfirmed { cause, .. } => store_failure(*cause),
        E::Commit(_) => Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "publication_uncertain"),
        error => {
            tracing::warn!(%error, "Answer store failure");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "answer_store_failure")
        }
    }
}
fn search_failure(error: crate::foreground_memory::search::Error) -> Failure {
    use crate::foreground_memory::search::Error as E;
    match error {
        E::Store(error) => error.into(),
        E::Auth(error) => error.into(),
        E::Service(_) => Failure::new(StatusCode::FORBIDDEN, "model_access_denied"),
        E::Model(error) => {
            use graphit_daemon::model_service::ModelErrorKind as K;
            match error.kind() {
                K::Cancelled | K::Deadline => {
                    Failure::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")
                }
                K::Selection => Failure::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "embedding_service_unavailable",
                ),
                _ => Failure::new(StatusCode::BAD_GATEWAY, "model_failure"),
            }
        }
        E::Operation(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::Interrupted | std::io::ErrorKind::TimedOut
            ) =>
        {
            Failure::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")
        }
        E::Operation(_) | E::Json(_) => {
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "answer_search_failure")
        }
    }
}

/// How one surface admits its caller. Project admissions are made only when an operation
/// needs one.
pub(crate) enum Admission<'a> {
    /// A local caller (runtime, Local profile, managed role): its admissions are ready.
    Ready {
        user: Option<Box<Principal>>,
        project: Option<Box<Principal>>,
    },
    /// A signed-in Web user or web MCP client: the Broker decides each project access.
    Broker {
        web: &'a Principal,
        issuer: &'a RoleIssuer,
        backend: &'a BrokerProjectAccess,
        project: Option<Box<(PublicationScope, VersionContext)>>,
    },
}
impl Admission<'_> {
    fn user(&self) -> Result<Principal, Failure> {
        let user = match self {
            Self::Ready { user, .. } => user.as_deref().cloned(),
            Self::Broker { web, .. } => Some((*web).clone()),
        };
        let user = user.ok_or_else(|| {
            Failure::new(StatusCode::BAD_REQUEST, "user_scope_unavailable")
                .with("this caller has no private USER Answers")
        })?;
        user.user()?;
        Ok(user)
    }
    async fn project(
        &self,
        write: bool,
        original: &RequestContext<'_>,
    ) -> Result<Principal, Failure> {
        let missing = || {
            Failure::new(StatusCode::BAD_REQUEST, "project_unavailable")
                .with("no project is selected")
        };
        match self {
            Self::Ready { project, .. } => project.as_deref().cloned().ok_or_else(missing),
            Self::Broker {
                web,
                issuer,
                backend,
                project,
            } => {
                let (scope, version) = project.as_deref().ok_or_else(missing)?;
                let need = if write {
                    Permission::MutateModule(Module::Answer)
                } else {
                    Permission::Read(Module::Answer)
                };
                Ok(issuer
                    .broker_project(
                        web,
                        backend,
                        ProjectSelection { scope, version },
                        need,
                        original,
                    )
                    .await?)
            }
        }
    }
}

/// What every operation shares: the request, the policy, the embedding model and how new
/// Answers record their origin.
pub(crate) struct Env<'a> {
    pub original: &'a RequestContext<'a>,
    pub policy: &'a TaskPolicy,
    pub model: Option<&'a MemoryJobResources>,
    pub origin: AnswerOrigin,
}
impl Env<'_> {
    pub(crate) fn read_limits(&self) -> Result<MemoryStoreReadLimits, Failure> {
        Ok(crate::foreground_memory::limits(self.policy)?)
    }
    pub(crate) fn write_limits(&self) -> Result<MemoryStoreWriteLimits, Failure> {
        Ok(crate::foreground_memory::mutation::write_limits(
            self.policy,
        )?)
    }
    fn binding(&self) -> Option<String> {
        match &self.origin {
            AnswerOrigin::Agent { binding, .. } | AnswerOrigin::Live { binding, .. } => {
                Some(binding.clone())
            }
            AnswerOrigin::Cli | AnswerOrigin::Ui => None,
        }
    }
}

/// An operation's result, and what it changed: the project's Answers, or the USER Answers of
/// the returned writer (the caller then wakes the background embedding of that corpus).
pub(crate) struct Outcome {
    pub value: Value,
    pub project_write: bool,
    pub user_write: Option<Principal>,
}

fn page(limit: Option<NonZeroUsize>, offset: Option<usize>) -> Result<AnswerPage, Failure> {
    let limit = limit.map_or(DEFAULT_LIMIT, NonZeroUsize::get);
    if limit > MAX_LIMIT {
        return Err(Failure::invalid("limit is at most 100"));
    }
    Ok(AnswerPage {
        offset: offset.unwrap_or(0),
        limit: NonZeroUsize::new(limit).expect("positive limit"),
    })
}
fn scope_name(scope: &AnswerScope) -> &'static str {
    match scope {
        AnswerScope::User => "user",
        AnswerScope::Project { .. } => "project",
    }
}
fn written(answer: &Answer) -> Value {
    json!({
        "id": answer.id,
        "scope": scope_name(&answer.scope),
        "revision": answer.revision,
        "title": answer.title,
    })
}
fn snippet(document: &str) -> String {
    let collapsed: String = document.split_whitespace().collect::<Vec<_>>().join(" ");
    match collapsed.char_indices().nth(SNIPPET_CHARS) {
        Some((end, _)) => format!("{}…", &collapsed[..end]),
        None => collapsed,
    }
}
fn hit(hit: &AnswerHit) -> Value {
    let answer = &hit.answer;
    json!({
        "id": answer.id,
        "scope": scope_name(&answer.scope),
        "revision": answer.revision,
        "title": answer.title,
        "question": answer.question,
        "snippet": snippet(&answer.document),
        "score": hit.score,
        "matched_revision": hit.matched_revision,
        "shared_from": answer.shared_from,
        "updated_by": answer.updated_by,
        "created_at": answer.created_at,
        "updated_at": answer.updated_at,
    })
}
fn search_value(mode: Mode, search: &AnswerSearch, degraded: Option<&str>) -> Value {
    let mut value = json!({
        "mode": mode,
        "total": search.total,
        "hits": search.hits.iter().map(hit).collect::<Vec<_>>(),
    });
    if let Some(unavailable) = &search.semantic_unavailable {
        value["semantic_unavailable"] = json!(unavailable);
    }
    if let Some(reason) = degraded {
        value["degraded"] = json!(reason);
    }
    value
}
fn list_value(answers: &[AnswerSummary], total: usize, next_offset: Option<usize>) -> Value {
    json!({
        "answers": answers,
        "total": total,
        "next_offset": next_offset,
        "next_cursor": next_offset.map(|offset| offset.to_string()),
    })
}

/// Where a quote sits in `document`: its offsets when given (checked by the store), else the
/// one place its text occurs.
pub(crate) fn locate(quote: Quote, document: &str) -> Result<AnswerQuote, Failure> {
    if quote.text.is_empty() {
        return Err(Failure::invalid("blank quote"));
    }
    match (quote.start, quote.end) {
        (Some(start), Some(end)) => Ok(AnswerQuote {
            text: quote.text,
            start,
            end,
        }),
        (None, None) => {
            let mut found = document.match_indices(quote.text.as_str());
            let (start, _) = found.next().ok_or_else(|| {
                Failure::new(StatusCode::CONFLICT, "answer_changed")
                    .with("the quoted passage does not occur in the Answer: read it again")
            })?;
            if found.next().is_some() {
                return Err(Failure::new(StatusCode::CONFLICT, "quote_ambiguous")
                    .with("the quoted passage occurs more than once: give start and end"));
            }
            let end = start + quote.text.len();
            Ok(AnswerQuote {
                text: quote.text,
                start: start as u64,
                end: end as u64,
            })
        }
        _ => Err(Failure::invalid(
            "give both quote start and end, or neither",
        )),
    }
}

/// The shared side of one scope: the facade calls are the same for USER and PROJECT.
macro_rules! side {
    ($user:expr, $store:ident => $body:expr) => {
        if $user {
            type $store = NativeUserAnswerStore;
            $body
        } else {
            type $store = NativeAnswerStore;
            $body
        }
    };
}

/// The caller admitted for `scope`, to read or (with `write`) to change Answers there.
pub(crate) async fn admit(
    admission: &Admission<'_>,
    scope: Scope,
    write: bool,
    original: &RequestContext<'_>,
) -> Result<Principal, Failure> {
    if scope == Scope::User {
        let principal = admission.user()?;
        authorize(&principal, Permission::ReadUser)?;
        authorize(&principal, Permission::Read(Module::Answer))?;
        if write {
            authorize(&principal, Permission::MutateUser)?;
            authorize(&principal, Permission::MutateModule(Module::Answer))?;
        }
        Ok(principal)
    } else {
        let principal = admission.project(write, original).await?;
        authorize(&principal, Permission::Read(Module::Answer))?;
        if write {
            authorize(&principal, Permission::MutateModule(Module::Answer))?;
        }
        Ok(principal)
    }
}

/// Run one Answer operation for an admitted caller.
pub(crate) async fn execute(
    admission: &Admission<'_>,
    scope: Scope,
    query: Query,
    env: &Env<'_>,
) -> Result<Outcome, Failure> {
    let original = env.original.snapshot();
    let user = scope == Scope::User;
    let write = query.writes();
    // Admit the caller for this scope, reading or writing.
    let admitted = match &query {
        Query::Share(_) | Query::Unshare(_) | Query::Shares(_) => None,
        _ => Some(admit(admission, scope, write, env.original).await?),
    };
    // A saved USER Answer gets vectors from its writer's background embedding.
    let user_write = (user && matches!(query, Query::Save(_)))
        .then(|| admitted.clone())
        .flatten();
    let value = match query {
        Query::List(input) => {
            let admitted = admitted.as_ref().expect("admitted scope");
            let page = page(input.limit, input.offset)?;
            let limits = env.read_limits()?;
            let list = side!(user, Store => Store::list(original, admitted, page, limits).await?);
            list_value(&list.answers, list.total, list.next_offset)
        }
        Query::Get(input) => {
            let admitted = admitted.as_ref().expect("admitted scope");
            let options = AnswerGetOptions {
                history: input.history,
                thread: input.thread,
            };
            let limits = env.read_limits()?;
            let detail = side!(user, Store => Store::get(original, admitted, input.id, options, limits).await?);
            json!(detail.ok_or(AnswerStoreError::NotFound)?)
        }
        Query::History(input) => {
            let admitted = admitted.as_ref().expect("admitted scope");
            let limits = env.read_limits()?;
            let history =
                side!(user, Store => Store::history(original, admitted, input.id, limits).await?);
            json!(history.ok_or(AnswerStoreError::NotFound)?)
        }
        Query::Search(input) => {
            let admitted = admitted.as_ref().expect("admitted scope");
            search(env, admitted, user, input).await?
        }
        Query::Save(input) => {
            let admitted = admitted.as_ref().expect("admitted scope");
            written(&save(env, admitted, user, *input).await?)
        }
        Query::Delete(input) => {
            let admitted = admitted.as_ref().expect("admitted scope");
            let limits = env.write_limits()?;
            let expected = match input.revision {
                Some(revision) => revision,
                None => current(env, admitted, user, input.id).await?.1,
            };
            let deleted = side!(user, Store => Store::delete(original, admitted, input.id, expected, limits).await?);
            json!({"id": deleted.id, "scope": scope_name(&deleted.scope), "revision": deleted.revision, "deleted": true})
        }
        Query::Share(input) => {
            let user_principal = admission.user()?;
            let project = admission.project(true, env.original).await?;
            let expected = match input.revision {
                Some(revision) => revision,
                None => current(env, &user_principal, true, input.id).await?.1,
            };
            let shared = NativeUserAnswerStore::share(
                original,
                &user_principal,
                &project,
                input.id,
                expected,
                env.write_limits()?,
            )
            .await?;
            return Ok(Outcome {
                value: written(&shared),
                project_write: true,
                user_write: None,
            });
        }
        Query::Unshare(input) => {
            let user_principal = admission.user()?;
            let project = admission.project(true, env.original).await?;
            let expected = match input.revision {
                Some(revision) => revision,
                None => current(env, &project, false, input.id).await?.1,
            };
            let unshared = NativeAnswerStore::unshare(
                original,
                &user_principal,
                &project,
                input.id,
                expected,
                env.write_limits()?,
            )
            .await?;
            return Ok(Outcome {
                value: written(&unshared),
                project_write: true,
                user_write: Some(user_principal),
            });
        }
        Query::Shares(input) => {
            let user_principal = admission.user()?;
            // Without a project, only the caller's own Answers are listed.
            let project = admission.project(false, env.original).await.ok();
            let filter = match input.state.unwrap_or_default() {
                ShareState::All => AnswerShareFilter::All,
                ShareState::Private => AnswerShareFilter::Private,
                ShareState::Shared => AnswerShareFilter::Shared,
            };
            let shares = NativeUserAnswerStore::shares(
                original,
                &user_principal,
                project.as_ref(),
                filter,
                page(input.limit, input.offset)?,
                env.read_limits()?,
            )
            .await?;
            json!(shares)
        }
    };
    original
        .check()
        .map_err(|_| Failure::new(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"))?;
    Ok(Outcome {
        value,
        project_write: write && !user,
        user_write,
    })
}

/// The current live Answer and its revision.
async fn current(
    env: &Env<'_>,
    admitted: &Principal,
    user: bool,
    id: AnswerId,
) -> Result<(Answer, NonZeroU64), Failure> {
    let original = env.original.snapshot();
    let limits = env.read_limits()?;
    let options = AnswerGetOptions::default();
    let detail = side!(user, Store => Store::get(original, admitted, id, options, limits).await?)
        .ok_or(AnswerStoreError::NotFound)?;
    let revision = NonZeroU64::new(detail.answer.revision)
        .ok_or(AnswerStoreError::Invalid("Answer without a revision"))?;
    Ok((detail.answer, revision))
}

fn references(
    env: &Env<'_>,
    admitted: &Principal,
    user: bool,
    references: Option<Vec<AuthoredReference>>,
) -> Result<Option<Vec<MemoryReference>>, Failure> {
    references
        .map(|references| {
            resolve_authored_references(env.original.snapshot(), admitted, user, &references)
        })
        .transpose()
        .map_err(Failure::from)
}

async fn save(
    env: &Env<'_>,
    admitted: &Principal,
    user: bool,
    input: Save,
) -> Result<Answer, Failure> {
    let original = env.original.snapshot();
    let limits = env.write_limits()?;
    let Some(id) = input.id else {
        if input.replacement.is_some() || input.revision.is_some() || input.note.is_some() {
            return Err(Failure::invalid(
                "replacement, revision and note only change an existing Answer",
            ));
        }
        let (Some(question), Some(document)) = (input.question, input.document) else {
            return Err(Failure::invalid(
                "a new Answer needs a question and a document",
            ));
        };
        let new = NewAnswer {
            question,
            document,
            title: input.title,
            origin: env.origin.clone(),
            references: references(env, admitted, user, input.references)?,
        };
        return Ok(side!(user, Store => Store::create(original, admitted, new, limits).await?));
    };
    if input.question.is_some() || input.title.is_some() {
        return Err(Failure::invalid(
            "an Answer's question and title are fixed; change its document",
        ));
    }
    let (current, read) = current(env, admitted, user, id).await?;
    let expected = input.revision.unwrap_or(read);
    let edit = match (input.document, input.replacement) {
        (Some(_), Some(_)) => {
            return Err(Failure::invalid(
                "give a document or a replacement, not both",
            ));
        }
        (Some(document), None) => Some(AnswerEdit::Document(document)),
        (None, Some(replacement)) => Some(AnswerEdit::Replacement {
            quote: locate(replacement.quote, &current.document)?,
            text: replacement.text,
        }),
        (None, None) if input.references.is_some() => None,
        (None, None) => {
            return Err(Failure::invalid(
                "an update needs a document, a replacement or references",
            ));
        }
    };
    let change = EditAnswer {
        expected_revision: expected,
        edit,
        note: input.note,
        references: references(env, admitted, user, input.references)?,
        turn_id: None,
        binding: env.binding(),
        model: None,
    };
    Ok(side!(user, Store => Store::edit(original, admitted, id, change, limits).await?))
}

async fn search(
    env: &Env<'_>,
    admitted: &Principal,
    user: bool,
    input: Search,
) -> Result<Value, Failure> {
    let limits = env.read_limits()?;
    let content = env.policy.content;
    if input.text.trim().is_empty()
        || input.text.contains('\0')
        || input.text.len() > content.max_scalar_bytes
    {
        return Err(Failure::invalid("search text must be non-blank and short"));
    }
    let top_k = input
        .limit
        .unwrap_or(NonZeroUsize::new(DEFAULT_LIMIT).expect("positive"));
    if top_k.get() > MAX_LIMIT {
        return Err(Failure::invalid("limit is at most 100"));
    }
    let original = env.original.snapshot();
    let mode = input.mode.unwrap_or_default();
    let lexical = || async {
        Ok::<_, Failure>(
            side!(user, Store => Store::search_lexical(original, admitted, &input.text, top_k, limits).await?),
        )
    };
    if mode == Mode::Fts {
        return Ok(search_value(mode, &lexical().await?, None));
    }
    let service = match env.model {
        Some(resources) => crate::foreground_memory::search::caller_service(resources, admitted)
            .map_err(search_failure)?
            .map(|service| (resources, service)),
        None => None,
    };
    let Some((resources, service)) = service else {
        // No embedding model serves this caller: rank lexically and say so.
        return Ok(search_value(
            Mode::Fts,
            &lexical().await?,
            Some("model_unavailable"),
        ));
    };
    let (identity, vector) = crate::foreground_memory::search::infer(
        resources,
        env.original,
        &service,
        input.text.clone(),
        ANSWER_DOCUMENT_RECIPE,
    )
    .await
    .map_err(search_failure)?;
    let found = if mode == Mode::Semantic {
        side!(user, Store => Store::search_semantic(original, admitted, identity, &vector, top_k, limits).await?)
    } else {
        side!(user, Store => Store::search_hybrid(original, admitted, identity, &input.text, &vector, top_k, limits).await?)
    };
    Ok(search_value(mode, &found, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_parse_lean_inputs_and_reject_unknown_fields() {
        let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
        assert!(matches!(
            Query::parse("answer_list", Value::Null),
            Ok(Query::List(_))
        ));
        assert!(matches!(
            Query::parse("user_answer_get", json!({"id":id,"thread":true})),
            Ok(Query::Get(Get { thread: true, .. }))
        ));
        assert!(matches!(
            Query::parse(
                "answer_save",
                json!({"id":id,"replacement":{"quote":{"text":"a"},"text":"b"}})
            ),
            Ok(Query::Save(_))
        ));
        assert!(Query::parse("answer_save", json!({"expected_revision":1})).is_err());
        assert!(Query::parse("answer_share", json!({})).is_err());
        assert!(Query::parse("answer_refine", json!({})).is_err());
        assert!(Query::parse("memory_list", json!({})).is_err());
        assert!(
            !Query::parse("answer_shares", json!({"state":"shared"}))
                .unwrap()
                .writes()
        );
        assert!(
            Query::parse("answer_unshare", json!({"id":id}))
                .unwrap()
                .writes()
        );
    }

    #[test]
    fn quotes_without_offsets_must_occur_once() {
        let quote = |text: &str| Quote {
            text: text.into(),
            start: None,
            end: None,
        };
        let located = locate(quote("beta"), "alpha beta gamma").unwrap();
        assert_eq!((located.start, located.end), (6, 10));
        assert_eq!(
            locate(quote("a"), "alpha").unwrap_err().code,
            "quote_ambiguous"
        );
        assert_eq!(
            locate(quote("delta"), "alpha").unwrap_err().code,
            "answer_changed"
        );
        let partial = Quote {
            text: "a".into(),
            start: Some(0),
            end: None,
        };
        assert_eq!(locate(partial, "a").unwrap_err().code, "invalid_arguments");
    }

    #[test]
    fn store_failures_map_to_stable_codes() {
        let code = |error: AnswerStoreError| {
            let failure = Failure::from(error);
            (failure.status, failure.code)
        };
        assert_eq!(
            code(AnswerStoreError::RevisionConflict {
                expected: 1,
                actual: 2
            }),
            (StatusCode::CONFLICT, "answer_changed")
        );
        assert_eq!(
            code(AnswerStoreError::QuoteMismatch),
            (StatusCode::CONFLICT, "answer_changed")
        );
        assert_eq!(
            code(AnswerStoreError::NotSharer),
            (StatusCode::FORBIDDEN, "not_sharer")
        );
        assert_eq!(
            code(AnswerStoreError::NotFound),
            (StatusCode::NOT_FOUND, "answer_not_found")
        );
        assert_eq!(
            code(AnswerStoreError::Store(MemoryStoreError::Request(
                std::io::ErrorKind::Unsupported.into()
            ))),
            (StatusCode::SERVICE_UNAVAILABLE, "answer_module_unavailable")
        );
        assert_eq!(snippet("a\n\n b"), "a b");
        assert!(snippet(&"x ".repeat(400)).ends_with('…'));
    }
}
