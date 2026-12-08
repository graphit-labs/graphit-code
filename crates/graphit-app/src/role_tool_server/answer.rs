//! Role Answer tools: the run's project only (a role has no USER scope). Scout and Tracker
//! read; the Scribe also saves and deletes.
use super::{State, ToolResult};
use crate::foreground_answers::{self as answers, Admission, Env, Query, Scope};
use graphit_auth::Principal;
use graphit_hub::{NativeBinding, policy::RequestContext};
use graphit_records::answer_store::model::AnswerOrigin;
use serde_json::{Value, json};

pub(super) async fn execute(
    state: &State,
    grant: &Principal,
    binding: NativeBinding,
    input: Option<Value>,
    original: &RequestContext<'_>,
    rescan: Option<&graphit_daemon::supervisor::ProjectRescanHandle>,
) -> ToolResult {
    let failure = |code: &'static str| json!({"code": code});
    let mut input = input.unwrap_or_default();
    let operation = input["operation"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| failure("invalid_arguments"))?;
    let query = Query::parse(&operation, input["input"].take()).map_err(failure)?;
    let admission = Admission::Ready {
        user: None,
        project: Some(Box::new(grant.clone())),
    };
    let model = state.tasks.memory_model().ok().flatten();
    let env = Env {
        original,
        policy: &state.task,
        model: model.as_deref(),
        origin: AnswerOrigin::Agent {
            binding: binding.as_str().to_owned(),
            session_id: None,
        },
    };
    match Box::pin(answers::execute(&admission, Scope::Project, query, &env)).await {
        Ok(outcome) => {
            if outcome.project_write
                && let Some(rescan) = rescan
            {
                rescan.request_records();
            }
            Ok(outcome.value)
        }
        Err(error) => Err(error.body()["error"].clone()),
    }
}
