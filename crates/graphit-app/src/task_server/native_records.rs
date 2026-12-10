//! Human Native record operations reuse the desktop producers and ordinary admissions.
//! This route never accepts managed-role or Web credentials and is not a Root MCP write catalogue.
use super::*;
use axum::{
    body::Bytes,
    response::{IntoResponse, Response},
};

fn failure(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({"error":{"code":code}}))).into_response()
}
pub(crate) async fn http(
    AxumState(server): AxumState<TaskServer>,
    Path(operation): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if headers.contains_key(axum::http::header::ORIGIN) {
        return failure(StatusCode::FORBIDDEN, "native_credentials_required");
    }
    let credential = match Credential::read(&headers, &server.0.policy) {
        Ok(value) if matches!(value.origin, Origin::Runtime | Origin::Local) => value,
        _ => return failure(StatusCode::FORBIDDEN, "native_credentials_required"),
    };
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        #[serde(default)]
        selection: super::request::Selection,
        input: Value,
        scope: Option<crate::memory_index_entry::Scope>,
    }
    let input: Input = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
    };
    if operation.starts_with("answer_") {
        // Answers default to the caller's private USER scope; a selection names the project
        // to share into, read or write.
        let scope = match input.scope {
            Some(crate::memory_index_entry::Scope::Project) => {
                crate::foreground_answers::Scope::Project
            }
            _ => crate::foreground_answers::Scope::User,
        };
        let arguments = Arguments {
            selection: input.selection,
            input: Some(input.input),
        };
        return answer(&server, &headers, credential, arguments, &operation, scope).await;
    }
    let input = Input {
        scope: Some(input.scope.unwrap_or_default()),
        ..input
    };
    let scope = input.scope.unwrap_or_default();
    if scope == crate::memory_index_entry::Scope::User
        && (input.selection.project_dir.is_some()
            || input.selection.project_id.is_some()
            || input.selection.project_version.is_some())
    {
        return failure(
            StatusCode::BAD_REQUEST,
            "user_scope_rejects_project_selection",
        );
    }
    if scope == crate::memory_index_entry::Scope::User && !operation.starts_with("memory_") {
        return failure(StatusCode::BAD_REQUEST, "user_scope_requires_memory");
    }
    let Some(mut query) = query(&operation, input.input) else {
        return failure(StatusCode::NOT_FOUND, "unknown_operation");
    };
    if operation == "mesh_save"
        && headers
            .get(crate::mcp_output::JSON_HEADER)
            .is_some_and(|value| value.as_bytes() == b"json")
        && let Some(query) = query.as_object_mut()
    {
        query.insert("origin".into(), json!("declared"));
    }
    let arguments = if matches!(
        operation.as_str(),
        "task_references"
            | "knowledge_references"
            | "index_status"
            | "index_run"
            | "mesh_read"
            | "mesh_save"
            | "mesh_delete"
    ) {
        Arguments {
            selection: input.selection,
            input: Some(query),
        }
    } else if operation.starts_with("knowledge_") {
        let parsed: crate::knowledge_catalogue::Query = match serde_json::from_value(query) {
            Ok(v) => v,
            Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
        };
        Arguments {
            selection: input.selection,
            input: Some(serde_json::to_value(parsed).expect("typed catalogue query")),
        }
    } else {
        let parsed: crate::foreground_memory::Query = match serde_json::from_value(query) {
            Ok(v) => v,
            Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
        };
        Arguments {
            selection: input.selection,
            input: Some(serde_json::to_value(parsed).expect("typed Memory query")),
        }
    };
    let user = scope == crate::memory_index_entry::Scope::User;
    let cancel = Cancellation::default();
    struct Cancel(Cancellation);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }
    let _guard = Cancel(cancel.clone());
    let original_cancel = cancel.clone();
    let owner = server.clone();
    let deadline = Instant::now() + server.0.policy.timeout;
    let handle = Handle::current();
    let (send, mut receive) = oneshot::channel();
    {
        let mut jobs = server.0.jobs.lock().await;
        while let Some(result) = jobs.try_join_next() {
            if result.is_err() {
                return failure(StatusCode::INTERNAL_SERVER_ERROR, "native_job_failed");
            }
        }
        jobs.spawn_blocking(move || {
            let result = handle.block_on(async {
                let original =
                    match RequestContext::new(owner.0.policy.content, &original_cancel, deadline) {
                        Ok(value) => value,
                        Err(_) => {
                            return failure(
                                StatusCode::REQUEST_TIMEOUT,
                                "request_cancelled_or_expired",
                            );
                        }
                    };
                let caller = match credential.authenticate(owner.0.auth.issuer()) {
                    Ok(value) => value,
                    Err(_) => {
                        return failure(
                            StatusCode::FORBIDDEN,
                            "authentication_or_permission_denied",
                        );
                    }
                };
                if user {
                    return user_memory(&owner, arguments, caller, &original).await;
                }
                match owner
                    .read_local(arguments, &operation, &caller, &original)
                    .await
                {
                    Ok(value) => value.into_response(),
                    Err(error) => error.into_response(),
                }
            });
            let _ = send.send(result);
        });
    }
    // Preserve receipts for confirmed writes even when delivery is cancelled.
    tokio::select! {
        result=&mut receive=>return result.unwrap_or_else(|_|failure(StatusCode::INTERNAL_SERVER_ERROR,"native_job_failed")),
        ()=server.0.stop.cancelled()=>{},
        ()=tokio::time::sleep_until(deadline.into())=>{},
    }
    cancel.cancel();
    receive
        .await
        .unwrap_or_else(|_| failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"))
}

/// `graphit answer refine`: start (or rejoin, by `turn_id`) a refinement and wait for it up to
/// half the request deadline. A refinement still running answers its status with
/// `timed_out: true`; the CLI asks again with the same `turn_id` until it finishes.
async fn refine(
    server: &TaskServer,
    mut arguments: Arguments,
    scope: crate::foreground_answers::Scope,
    caller: &Principal,
    user: Option<Principal>,
    original: &RequestContext<'_>,
) -> Response {
    if let Some(Value::Object(input)) = &mut arguments.input {
        input.entry("scope").or_insert_with(|| json!(scope));
    }
    let job = match server.local_refine(arguments, caller, user, original).await {
        Ok(job) => job,
        Err(error) => return error.into_response(),
    };
    let until = Instant::now() + server.0.policy.timeout / 2;
    let finished = tokio::select! {
        finished = job.wait(until) => finished,
        () = server.0.stop.cancelled() => false,
    };
    if !finished {
        let mut status = job.status();
        status["timed_out"] = json!(true);
        return Json(status).into_response();
    }
    match job.failure() {
        Some(failure) => failure.into_response(),
        None => Json(job.status()).into_response(),
    }
}

/// One Answer operation for a runtime or Local caller, run like the other native operations:
/// on the server's job set, within the policy deadline, receipts kept after a cancelled
/// delivery. The JSON delivery header marks a CLI caller; others are agents.
async fn answer(
    server: &TaskServer,
    headers: &HeaderMap,
    credential: Credential,
    arguments: Arguments,
    operation: &str,
    scope: crate::foreground_answers::Scope,
) -> Response {
    use graphit_records::answer_store::model::AnswerOrigin;
    let origin = if headers
        .get(crate::mcp_output::JSON_HEADER)
        .is_some_and(|value| value.as_bytes() == b"json")
    {
        AnswerOrigin::Cli
    } else {
        AnswerOrigin::Agent {
            binding: server.0.policy.binding.as_str().to_owned(),
            session_id: None,
        }
    };
    let cancel = Cancellation::default();
    struct Cancel(Cancellation);
    impl Drop for Cancel {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }
    let _guard = Cancel(cancel.clone());
    let original_cancel = cancel.clone();
    let owner = server.clone();
    let operation = operation.to_owned();
    let deadline = Instant::now() + server.0.policy.timeout;
    let handle = Handle::current();
    let (send, mut receive) = oneshot::channel();
    {
        let mut jobs = server.0.jobs.lock().await;
        while let Some(result) = jobs.try_join_next() {
            if result.is_err() {
                return failure(StatusCode::INTERNAL_SERVER_ERROR, "native_job_failed");
            }
        }
        jobs.spawn_blocking(move || {
            let result = handle.block_on(async {
                let Ok(original) =
                    RequestContext::new(owner.0.policy.content, &original_cancel, deadline)
                else {
                    return failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired");
                };
                let issuer = owner.0.auth.issuer();
                let Ok(caller) = credential.authenticate(issuer) else {
                    return failure(StatusCode::FORBIDDEN, "authentication_or_permission_denied");
                };
                // A Broker-mode runtime reaches its USER scope as the verified Broker account.
                let user = match crate::foreground_user_memory::native_verifier(
                    issuer,
                    &caller,
                    owner.0.native_verifiers.as_deref(),
                )
                .await
                {
                    Ok(Some(verifier)) => issuer
                        .authenticate_native(&caller, &verifier, &original)
                        .await
                        .ok(),
                    Ok(None) => None,
                    Err(_) => None,
                };
                if operation == "answer_refine" {
                    return refine(&owner, arguments, scope, &caller, user, &original).await;
                }
                match owner
                    .local_answer(
                        arguments, &operation, scope, &caller, user, origin, &original,
                    )
                    .await
                {
                    Ok(value) => Json(value).into_response(),
                    Err(error) => error.into_response(),
                }
            });
            let _ = send.send(result);
        });
    }
    tokio::select! {
        result=&mut receive=>return result.unwrap_or_else(|_|failure(StatusCode::INTERNAL_SERVER_ERROR,"native_job_failed")),
        ()=server.0.stop.cancelled()=>{},
        ()=tokio::time::sleep_until(deadline.into())=>{},
    }
    cancel.cancel();
    receive
        .await
        .unwrap_or_else(|_| failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"))
}

/// The typed query of one native record operation, shared with Broker MCP callers.
pub(crate) fn query(operation: &str, input: Value) -> Option<Value> {
    Some(match operation {
        "task_references"
        | "knowledge_references"
        | "index_status"
        | "index_run"
        | "mesh_read"
        | "mesh_delete" => input,
        // A CLI caller declares; every other caller is an agent.
        "mesh_save" => {
            let mut input = input;
            if let Some(input) = input.as_object_mut() {
                input.remove("origin");
            }
            input
        }
        "knowledge_list" => json!({"List": input}),
        "knowledge_lint" => json!({"Lint": input}),
        "memory_list" => json!({"List": input}),
        "memory_get" => json!({"Get": input}),
        "memory_history" => json!({"History": input}),
        "memory_search" => json!({"Search": input}),
        "memory_create" => json!({"Mutation": {"Create": input}}),
        "memory_update" => json!({"Mutation": {"Update": input}}),
        "memory_delete" => json!({"Mutation": {"Delete": input}}),
        "memory_dream_apply" => json!({"Dream": input}),
        _ => return None,
    })
}

async fn user_memory(
    server: &TaskServer,
    arguments: Arguments,
    caller: graphit_auth::Principal,
    original: &RequestContext<'_>,
) -> Response {
    let issuer = server.0.auth.issuer();
    let identity = async {
        let denied = || failure(StatusCode::FORBIDDEN, "user_memory_access_denied");
        let verifier = crate::foreground_user_memory::native_verifier(
            issuer,
            &caller,
            server.0.native_verifiers.as_deref(),
        )
        .await
        .map_err(|_| denied())?;
        let caller = if let Some(verifier) = &verifier {
            issuer
                .authenticate_native(&caller, verifier, original)
                .await
                .map_err(|_| denied())?
        } else {
            caller
        };
        server
            .execute_user_memory(arguments, &caller, original)
            .await
    }
    .await;
    identity.into_response()
}

impl TaskServer {
    #[expect(
        clippy::result_large_err,
        reason = "The ready HTTP response is returned to the router unchanged."
    )]
    pub(crate) async fn execute_user_memory(
        &self,
        arguments: Arguments,
        caller: &graphit_auth::Principal,
        original: &RequestContext<'_>,
    ) -> Result<browser::BrowserReadOutput, Response> {
        use graphit_auth::{Permission, authorize};
        caller
            .user()
            .map_err(|_| failure(StatusCode::FORBIDDEN, "user_memory_access_denied"))?;
        let denied = |_| failure(StatusCode::FORBIDDEN, "authentication_or_permission_denied");
        let query: crate::foreground_memory::Query = serde_json::from_value(
            arguments
                .input
                .ok_or_else(|| failure(StatusCode::FORBIDDEN, "invalid_arguments"))?,
        )
        .map_err(|_| failure(StatusCode::FORBIDDEN, "invalid_arguments"))?;
        let output = match query {
            crate::foreground_memory::Query::Mutation(input) => {
                authorize(caller, Permission::MutateUser).map_err(denied)?;
                authorize(caller, Permission::WriteMemory).map_err(denied)?;
                crate::foreground_memory::mutation::user(
                    original.snapshot(),
                    caller,
                    &self.0.policy,
                    *input,
                )
                .await
                .map(browser::BrowserReadOutput::MemoryWrite)
                .map_err(|error| browser::ReadFailure::memory(error).into_response())?
            }
            query => {
                authorize(caller, Permission::ReadUser).map_err(denied)?;
                authorize(caller, Permission::Read(Module::Memory)).map_err(denied)?;
                let bytes = match query {
                    crate::foreground_memory::Query::Search(input) => {
                        crate::foreground_memory::search::user(
                            original,
                            caller,
                            &self.0.policy,
                            input,
                            self.memory_model()
                                .map_err(|_| failure(StatusCode::FORBIDDEN, "model_failure"))?
                                .as_deref(),
                        )
                        .await
                        .map_err(|error| {
                            browser::ReadFailure::memory_search(error).into_response()
                        })?
                    }
                    query => crate::foreground_user_memory::read(
                        original.snapshot(),
                        caller,
                        &self.0.policy,
                        query,
                    )
                    .await
                    .map_err(|error| browser::ReadFailure::memory(error).into_response())?,
                };
                browser::BrowserReadOutput::Encoded(bytes)
            }
        };
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use graphit_auth::Permission;
    use graphit_core::module_settings::Module;
    use tower::ServiceExt;
    async fn call(
        server: &TaskServer,
        raw: &str,
        operation: &str,
        input: Value,
    ) -> (StatusCode, Value) {
        let response = server
            .native_router()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/api/records/native/{operation}"))
                    .header("content-type", "application/json")
                    .header("x-graphit-auth-origin", "runtime")
                    .header("authorization", format!("Bearer {raw}"))
                    .body(Body::from(
                        serde_json::to_vec(&json!({"input":input})).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        (
            status,
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap(),
        )
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_memory_crud_history_marks_and_denial_use_real_store() {
        let (_temp, server, raw) = super::super::tests::fixture_with_root_names(
            &[Permission::Read(Module::Memory), Permission::WriteMemory],
            &[],
        );
        let (status, empty) = call(&server, &raw, "memory_list", json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empty["native"]["state"], "no_corpus");
        let (status, created) = call(&server, &raw, "memory_create", json!({"title":"Decision","body":"literal body Ω\nsecond line","classification":"decision","tags":["cli"]})).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["revision"], 1, "{created}");
        let id = created["id"].clone();
        assert!(id.is_string(), "{created}");
        let (status, marked) = call(
            &server,
            &raw,
            "memory_update",
            json!({"id":id,"mandatory":true,"important":true}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{marked}");
        assert_eq!(marked["revision"], 2, "{marked}");
        let (_, listed) = call(
            &server,
            &raw,
            "memory_list",
            json!({"mandatory":true,"important":true}),
        )
        .await;
        assert_eq!(listed["native"]["memories"].as_array().unwrap().len(), 1);
        let (status, fetched) = call(&server, &raw, "memory_get", json!({"id":id})).await;
        assert_eq!(status, StatusCode::OK, "{fetched}");
        assert!(fetched.to_string().contains("literal body Ω"));
        let (status, found) = call(
            &server,
            &raw,
            "memory_search",
            json!({"text":"literal","top_k":5,"mode":"fts","filter":{}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{found}");
        assert!(found.to_string().contains(id.as_str().unwrap()), "{found}");
        let (status, deleted) = call(&server, &raw, "memory_delete", json!({"id":id})).await;
        assert_eq!(status, StatusCode::OK, "{deleted}");
        let (status, history) = call(&server, &raw, "memory_history", json!({"id":id})).await;
        assert_eq!(status, StatusCode::OK, "{history}");
        assert!(history.to_string().contains("literal body Ω"));
        assert_eq!(
            call(&server, "wrong", "memory_list", json!({})).await.0,
            StatusCode::FORBIDDEN
        );
        server.shutdown().await.unwrap();
    }
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn knowledge_catalogue_lint_uses_actual_eof_generation_and_reports_locations() {
        let (_temp, server, raw) = super::super::tests::fixture_with_root_names(
            &[
                Permission::Read(Module::Knowledge),
                Permission::MutateModule(Module::Knowledge),
            ],
            &[],
        );
        let (status, missing) = call(&server, &raw, "knowledge_list", json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(missing["state"], "no_corpus");
        let first =
            super::super::browser::records_fixture::page("first", "First", &["missing-target"]);
        let mut second = super::super::browser::records_fixture::page("second", "Second", &[]);
        second.source_path = "docs/second.md";
        super::super::browser::knowledge_fixture::seed(&server, &raw, 0, &[first, second]).await;
        let (status, one) = call(&server, &raw, "knowledge_list", json!({"page_size":1})).await;
        assert_eq!(status, StatusCode::OK, "{one}");
        assert_eq!(one["documents"].as_array().unwrap().len(), 1);
        assert!(one["next_cursor"].is_object());
        let (_, two) = call(
            &server,
            &raw,
            "knowledge_list",
            json!({"page_size":1,"cursor":one["next_cursor"]}),
        )
        .await;
        assert_ne!(one["documents"][0]["slug"], two["documents"][0]["slug"]);
        assert_eq!(one["generation"], two["generation"]);
        assert!(two["next_cursor"].is_null());
        assert_eq!(
            call(
                &server,
                &raw,
                "knowledge_list",
                json!({"page_size":1,"filter":{"kind":"other"},"cursor":one["next_cursor"]})
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        let (status, lint) = call(&server, &raw, "knowledge_lint", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{lint}");
        assert!(lint["issue_count"].as_u64().unwrap() > 0);
        assert!(
            lint["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["code"] == "broken_link" && f["location"]["source_path"].is_string())
        );
        server.shutdown().await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn references_keep_foreign_targets_as_data_and_retain_origin_admission() {
        let (_temp, server, raw) = super::super::tests::fixture_with_root_names(&[], &[]);
        let credential = || Credential {
            role_binding: None,
            bearer: zeroize::Zeroizing::new(raw.clone()),
            origin: Origin::Runtime,
        };
        let save = |input: Value| {
            server.call(
                serde_json::from_value(json!({"input":input})).unwrap(),
                "save",
                true,
                credential(),
                CancellationToken::new(),
            )
        };
        let session = save(json!({"kind":"session","title":"Source"}))
            .await
            .unwrap_or_else(|e| panic!("{}", e.code));
        let foreign = "00000000000000000000000001";
        let task = save(json!({"kind":"task","session_id":session["id"],"title":"Source","references":[{"target":{"type":"knowledge","id":"external-guide","scope":"project","scope_id":foreign,"context":"imported@1"},"relation":"depends_on"}]}))
            .await
            .unwrap_or_else(|e| panic!("{}", e.code));
        let id = task["id"].clone();
        let (status, references) = call(
            &server,
            &raw,
            "task_references",
            json!({"focus":{"task":id},"page_size":1}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{references}");
        let mut collected = references.to_string();
        let mut cursor = references["published"]["outgoing"]["next_cursor"].clone();
        while !cursor.is_null() {
            let (status, page) = call(
                &server,
                &raw,
                "task_references",
                json!({"focus":{"task":id},"page_size":1,"outgoing_cursor":cursor}),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            collected.push_str(&page.to_string());
            cursor = page["published"]["outgoing"]["next_cursor"].clone();
        }
        assert!(collected.contains("external-guide"), "{collected}");
        assert!(collected.contains(foreign));
        assert!(collected.contains("imported@1"));
        let (status, backlinks) = call(&server, &raw, "task_references", json!({"target":{"target_kind":"knowledge","scope":{"project":foreign},"id":"external-guide","context":"imported@1"},"page_size":1})).await;
        assert_eq!(status, StatusCode::OK, "{backlinks}");
        assert_eq!(
            backlinks["published"]["incoming"]["results"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(backlinks.to_string().contains(id.as_str().unwrap()));

        let (status, _) = call(
            &server,
            &raw,
            "knowledge_references",
            json!({"outgoing":"external-guide","page_size":1}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            call(
                &server,
                "wrong",
                "task_references",
                json!({"focus":{"task":id},"page_size":1})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        server.shutdown().await.unwrap();
    }
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn index_requests_use_actual_supervisor_and_native_publication_without_claiming_early_completion()
     {
        use graphit_daemon::{
            supervisor::{ProjectContext, ProjectSupervisor},
            watcher::WatchConfig,
        };
        let (_temp, server, raw) = super::super::tests::fixture_with_root_names(
            &[
                Permission::Read(Module::Knowledge),
                Permission::MutateModule(Module::Knowledge),
                Permission::Configure,
            ],
            &[],
        );
        let snapshot = server.0.live_projects.snapshot().unwrap();
        let (paths, id, version) = snapshot.projects[0].clone();
        let context = ProjectContext { id, version };
        let key = context.key();
        let (status, missing) = call(&server, &raw, "index_status", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{missing}");
        assert_eq!(missing["state"], "no_corpus");
        let control = Arc::clone(&server.0.indices);
        let owner = server.clone();
        let token = raw.clone();
        let mut initial = true;
        let supervisor = ProjectSupervisor::start(
            context,
            WatchConfig {
                root: paths.root().to_owned(),
                ast: Default::default(),
                wiki: Default::default(),
                control_files: vec![],
                control_directories: vec![],
                debounce: Duration::from_millis(10),
            },
            move |context, batch, _cancel| {
                let control = Arc::clone(&control);
                let owner = owner.clone();
                let token = token.clone();
                let first = std::mem::replace(&mut initial, false);
                async move {
                    let ticket = control.begin_batch(&context.key(), batch.rescan);
                    control.observe(
                        &context.key(),
                        "knowledge.documents_lexical",
                        "running",
                        None,
                        None,
                    );
                    let page =
                        super::super::browser::records_fixture::page("indexed", "Indexed", &[]);
                    // Reconcile the actual native Knowledge producer, not a fake completion counter.
                    if first {
                        super::super::browser::knowledge_fixture::seed(&owner, &token, 0, &[page])
                            .await;
                    }
                    control.observe(
                        &context.key(),
                        "knowledge.documents_lexical",
                        "completed",
                        None,
                        None,
                    );
                    control.end_batch(&context.key(), ticket);
                    Ok(())
                }
            },
        )
        .await
        .unwrap();
        server
            .0
            .indices
            .attach(Arc::from(vec![supervisor.rescan_handle()]))
            .unwrap();
        let (status, accepted) = call(&server, &raw, "index_run", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["accepted"], true);
        let (status, followed) = call(&server, &raw, "index_run", json!({"wait_ms":2000})).await;
        assert_eq!(status, StatusCode::OK, "{followed}");
        assert_eq!(followed["processed"], true, "{followed}");
        assert_eq!(followed["timed_out"], false);
        let (_, catalogue) = call(&server, &raw, "knowledge_list", json!({})).await;
        assert_eq!(catalogue["documents"].as_array().unwrap().len(), 1);
        assert!(
            server.0.indices.snapshot(&key).unwrap().phases["knowledge.documents_lexical"]
                .last_completed_at
                .is_some()
        );
        supervisor.stop().await.unwrap();
        assert_eq!(
            call(&server, &raw, "index_run", json!({})).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        server.shutdown().await.unwrap();
    }
}
