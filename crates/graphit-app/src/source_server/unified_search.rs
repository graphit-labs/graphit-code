//! `search` on Root and in the local UI: each leg runs through the Root handler of its
//! catalogue entry with the caller's own credential, so a leg the credential cannot read is
//! skipped or refused exactly as the entry itself would be.
use super::agent_calls::{Selected, knowledge_source};
use super::*;
use crate::agent_catalog::{self as catalog, Entry};
use crate::unified_search::{self as search, Caller, Leg, Scope};
use futures_util::future::BoxFuture;
use graphit_auth::{Permission, Principal};
use serde_json::Map;

type Args = Map<String, Value>;

struct RootLegs<'a> {
    server: &'a SourceServer,
    headers: &'a axum::http::HeaderMap,
    cancelled: CancellationToken,
    selected: Selected,
    principal: Option<Principal>,
}

/// A handler's result as the leg's output or failure.
fn output(result: CallToolResult) -> Result<Value, Value> {
    let value = result.structured_content.unwrap_or_else(|| {
        let message = result
            .content
            .iter()
            .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
            .collect::<Vec<_>>()
            .join("\n");
        json!({"message": message})
    });
    if result.is_error == Some(true) {
        Err(value)
    } else {
        Ok(value)
    }
}
fn refused(code: &str) -> Result<Value, Value> {
    Err(json!({"code": code}))
}

impl RootLegs<'_> {
    async fn run(&self, entry: &'static Entry, mut args: Args) -> Result<Value, Value> {
        let server = self.server;
        // The project was resolved once for the whole search.
        args.remove("project");
        let mut out = Args::new();
        let result = match entry.name {
            catalog::TASK_FIND => {
                let Ok(selection) = self.selected.selection() else {
                    return refused("project_context_unsupported");
                };
                server
                    .call_task_with(
                        "find",
                        selection,
                        args,
                        self.headers,
                        self.cancelled.clone(),
                    )
                    .await
            }
            catalog::MEMORY_SEARCH => {
                let user = args.remove("scope") == Some(json!("user"));
                let (operation, input) = catalog::memory_input(entry.name, args);
                let body = if user {
                    json!({"scope": "user", "input": input})
                } else {
                    let Ok(selection) = self.selected.selection() else {
                        return refused("project_context_unsupported");
                    };
                    json!({"selection": selection, "input": input})
                };
                server
                    .forward_with(operation, body, self.headers, &self.cancelled)
                    .await
            }
            catalog::ANSWER_SEARCH => {
                let Ok((operation, scope, input)) = catalog::answer_input(entry.name, args, "user")
                else {
                    return refused("invalid_arguments");
                };
                let selection = match (scope, self.selected.selection()) {
                    (_, Ok(selection)) => selection,
                    ("user", Err(_)) => json!({}),
                    (_, Err(code)) => return refused(code),
                };
                let body = json!({"scope": scope, "selection": selection, "input": input});
                server
                    .forward_with(operation, body, self.headers, &self.cancelled)
                    .await
            }
            catalog::KNOWLEDGE_SEARCH => {
                let mut query = Args::new();
                for (key, renamed) in [("query", "query"), ("mode", "mode"), ("limit", "page_size")]
                {
                    if let Some(value) = args.remove(key) {
                        query.insert(renamed.into(), value);
                    }
                }
                out.insert("search".into(), Value::Object(query));
                if let Err(code) = knowledge_source(&self.selected, &mut out) {
                    return refused(code);
                }
                knowledge_search::call_with(
                    server,
                    CallToolRequestParams::new(knowledge_search::TOOL).with_arguments(out),
                    self.headers,
                    self.cancelled.clone(),
                )
                .await
            }
            catalog::KNOWLEDGE_LIST => {
                let Ok(selection) = self.selected.selection() else {
                    return refused("project_context_unsupported");
                };
                let mut input = Args::new();
                if let Some(limit) = args.remove("limit") {
                    input.insert("page_size".into(), limit);
                }
                let body = json!({"selection": selection, "input": input});
                server
                    .forward_with("knowledge_list", body, self.headers, &self.cancelled)
                    .await
            }
            catalog::AST_SEARCH => {
                for (key, renamed) in [("query", "query"), ("mode", "mode"), ("limit", "k")] {
                    if let Some(value) = args.remove(key) {
                        out.insert(renamed.into(), value);
                    }
                }
                if let Err(code) = self.selected.flat(&mut out, true) {
                    return refused(code);
                }
                server
                    .graph_server()
                    .call_search_mcp(
                        server,
                        CallToolRequestParams::new(semantic::TOOL).with_arguments(out),
                        self.headers.clone(),
                        self.cancelled.clone(),
                    )
                    .await
            }
            _ => return refused("unknown_tool"),
        };
        output(result)
    }
}

impl Caller for RootLegs<'_> {
    fn skip(&self, leg: Leg) -> Option<&'static str> {
        let entry = leg.entry();
        if let Some(module) = entry.need.module()
            && !self.server.module_enabled(module)
        {
            return Some("disabled");
        }
        if !self.server.entry_available(entry) {
            return Some("unavailable");
        }
        if let Some(principal) = &self.principal
            && (!entry.need.granted(principal)
                || (leg.scope == Scope::User && !principal.has(Permission::ReadUser)))
        {
            return Some("permission");
        }
        // An installed context has Knowledge and code, not records.
        let records = !matches!(
            leg.kind,
            catalog::input::SearchKind::Knowledge | catalog::input::SearchKind::Ast
        );
        if records && leg.scope == Scope::Project && matches!(self.selected, Selected::Context(_)) {
            return Some("unavailable");
        }
        None
    }
    fn version(&self) -> Option<String> {
        match &self.selected {
            Selected::Local { version, .. } => Some(version.clone()),
            Selected::Context(context) => context.rsplit_once('@').map(|(_, v)| v.to_owned()),
            Selected::Default => {
                let snapshot = self.server.0.live_projects.snapshot().ok()?;
                let current = snapshot.current?;
                Some(snapshot.projects.get(current)?.2.version().to_owned())
            }
        }
    }
    fn call(&self, entry: &'static Entry, args: Args) -> BoxFuture<'_, Result<Value, Value>> {
        Box::pin(self.run(entry, args))
    }
}

impl SourceServer {
    /// Run `search` with a Root or runtime credential (`headers`) for the resolved project.
    pub(super) async fn unified_search(
        &self,
        args: Args,
        selected: Selected,
        headers: &axum::http::HeaderMap,
        cancelled: CancellationToken,
    ) -> CallToolResult {
        let request = match search::Request::parse(&args, jiff::Timestamp::now()) {
            Ok(request) => request,
            Err(code) => return crate::mcp_output::error(code, code.replace('_', " ")),
        };
        let legs = RootLegs {
            server: self,
            headers,
            cancelled,
            selected,
            principal: self.graph_server().mcp_caller(headers).ok(),
        };
        let deadline = Instant::now() + self.0.policy.timeout;
        crate::mcp_output::typed(search::run(&legs, &request, deadline).await)
    }

    /// `POST /api/search` of the local UI: the body is the `search` tool input.
    pub(super) async fn local_search(
        &self,
        bytes: &[u8],
        headers: &axum::http::HeaderMap,
        original: &RequestContext<'_>,
    ) -> Result<Value, (axum::http::StatusCode, Value)> {
        use axum::http::StatusCode;
        let bad = |code: &str| (StatusCode::BAD_REQUEST, search::invalid(code));
        let mut args: Args = serde_json::from_slice(bytes).map_err(|_| bad("invalid_arguments"))?;
        let project = match args.remove("project") {
            None | Some(Value::Null) => None,
            Some(Value::String(project)) => Some(project),
            Some(_) => return Err(bad("invalid_project")),
        };
        let selected = self.select(project.as_deref()).map_err(bad)?;
        let transport = CancellationToken::new();
        let work = self.unified_search(args, selected, headers, transport.clone());
        tokio::pin!(work);
        let deadline = original
            .snapshot()
            .required_deadline()
            .map_err(|_| bad("request_cancelled_or_expired"))?;
        let result = tokio::select! {
            result = &mut work => result,
            () = original.snapshot().cancellation().cancelled() => { transport.cancel(); work.await },
            () = tokio::time::sleep_until(deadline.into()) => { transport.cancel(); work.await },
        };
        match output(result) {
            Ok(value) => Ok(value),
            Err(value) => Err((StatusCode::BAD_REQUEST, value)),
        }
    }
}

/// `search` for a Broker user (web MCP and the Broker web UI): each leg runs through the
/// Broker-mode path of its entry, where the Broker decides the project and module per call.
struct BrokerLegs<'a> {
    server: &'a SourceServer,
    principal: &'a Principal,
    backend: &'a graphit_auth::broker::project_access::BrokerProjectAccess,
    original: &'a RequestContext<'a>,
    project: Option<String>,
}
impl BrokerLegs<'_> {
    async fn run(&self, entry: &'static Entry, args: Args) -> Result<Value, Value> {
        let response = Box::pin(self.server.broker_response(
            entry.name,
            args,
            self.principal,
            self.backend,
            self.original,
        ))
        .await
        .map_err(|code| json!({"code": code}))?;
        let status = response.status();
        let bytes = axum::body::to_bytes(
            response.into_body(),
            self.server.0.policy.content.max_output_bytes,
        )
        .await
        .map_err(|_| json!({"code": "result_limit"}))?;
        let value = serde_json::from_slice::<Value>(&bytes)
            .unwrap_or_else(|_| json!({"message": String::from_utf8_lossy(&bytes)}));
        if status.is_success() {
            return Ok(value);
        }
        let mut value = match value {
            Value::Object(object) => object,
            other => Map::from_iter([("message".to_owned(), other)]),
        };
        value.insert("http_status".into(), status.as_u16().into());
        Err(Value::Object(value))
    }
}
impl Caller for BrokerLegs<'_> {
    fn skip(&self, leg: Leg) -> Option<&'static str> {
        let entry = leg.entry();
        if let Some(module) = entry.need.module()
            && !self.server.module_enabled(module)
        {
            return Some("disabled");
        }
        if broker_calls::unavailable(entry.name).is_some() {
            return Some("unavailable");
        }
        None
    }
    fn version(&self) -> Option<String> {
        let snapshot = self.server.0.live_projects.snapshot().ok()?;
        catalog::local_project(&snapshot, self.project.clone().map(Value::from))
            .ok()
            .map(|(_, _, version)| version.version().to_owned())
    }
    fn call(&self, entry: &'static Entry, args: Args) -> BoxFuture<'_, Result<Value, Value>> {
        Box::pin(self.run(entry, args))
    }
}

impl SourceServer {
    /// Run `search` for a Broker principal; the input is the `search` tool input.
    pub(crate) async fn broker_search(
        &self,
        args: Args,
        principal: &Principal,
        backend: &graphit_auth::broker::project_access::BrokerProjectAccess,
        original: &RequestContext<'_>,
    ) -> Result<Value, Value> {
        let request =
            search::Request::parse(&args, jiff::Timestamp::now()).map_err(search::invalid)?;
        let legs = BrokerLegs {
            server: self,
            principal,
            backend,
            original,
            project: request.project.clone(),
        };
        let deadline = original
            .snapshot()
            .required_deadline()
            .map_err(|_| search::invalid("request_cancelled_or_expired"))?;
        Ok(search::run(&legs, &request, deadline).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::{brand::Brand, module_settings::Module};

    const READ_ALL: [Permission; 11] = [
        Permission::Read(Module::Task),
        Permission::Read(Module::Memory),
        Permission::Read(Module::Knowledge),
        Permission::Read(Module::Ast),
        Permission::Read(Module::Answer),
        Permission::WriteTask,
        Permission::CoordinateTask,
        Permission::WriteMemory,
        Permission::ReadUser,
        Permission::MutateUser,
        Permission::MutateModule(Module::Answer),
    ];

    struct Root {
        fixture: super::super::test_fixture::Fixture,
        headers: axum::http::HeaderMap,
        selected: Selected,
    }
    fn root(permissions: &[Permission]) -> Root {
        let mut fixture = super::super::test_fixture::fixture(
            permissions,
            Brand::default(),
            graphit_hub::NativeBinding::Codex,
        );
        let policy = crate::foreground_tasks::task_policy(
            &fixture.server.0.policy.native_install.hub,
            graphit_hub::NativeBinding::Codex,
        )
        .unwrap();
        fixture.server.attach_tasks(policy).unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", fixture.raw).parse().unwrap(),
        );
        headers.insert("x-graphit-auth-origin", "runtime".parse().unwrap());
        let dir = fixture.projects[0].0.root().display().to_string();
        let selected = fixture.server.select(Some(&dir)).unwrap();
        Root {
            fixture,
            headers,
            selected,
        }
    }
    impl Root {
        async fn write(&self, operation: &str, body: Value) -> Value {
            let result = self
                .fixture
                .server
                .forward_with(operation, body, &self.headers, &CancellationToken::new())
                .await;
            output(result).unwrap_or_else(|error| panic!("{operation}: {error}"))
        }
        async fn seed(&self) -> (String, String) {
            let selection = self.selected.selection().unwrap();
            let session = output(
                self.fixture
                    .server
                    .call_task_with(
                        "save",
                        selection.clone(),
                        json!({"kind":"session","title":"Retry policy rollout",
                            "description":"Move webhook retries to the queue",
                            "strategy":"Queue first"})
                        .as_object()
                        .unwrap()
                        .clone(),
                        &self.headers,
                        CancellationToken::new(),
                    )
                    .await,
            )
            .unwrap();
            let save = |args: Value| args.as_object().unwrap().clone();
            let (operation, input) = catalog::memory_input(
                catalog::MEMORY_SAVE,
                save(
                    json!({"title":"Retry policy","body":"Webhook retries belong to the queue",
                    "classification":"decision"}),
                ),
            );
            let memory = self
                .write(operation, json!({"selection": selection, "input": input}))
                .await;
            let (operation, input) = catalog::memory_input(
                catalog::MEMORY_SAVE,
                save(
                    json!({"title":"My retry policy notes","body":"Retry tips I keep",
                    "classification":"fact"}),
                ),
            );
            self.write(operation, json!({"scope": "user", "input": input}))
                .await;
            let (operation, scope, input) = catalog::answer_input(
                catalog::ANSWER_SAVE,
                save(json!({"question":"What is the retry policy?",
                    "document":"Retries are redelivered by the queue."})),
                "user",
            )
            .unwrap();
            self.write(
                operation,
                json!({"scope": scope, "selection": selection, "input": input}),
            )
            .await;
            (
                session["id"].as_str().unwrap().to_owned(),
                memory["id"].as_str().unwrap().to_owned(),
            )
        }
        async fn search(&self, args: Value) -> Value {
            let result = self
                .fixture
                .server
                .unified_search(
                    args.as_object().unwrap().clone(),
                    self.selected.clone(),
                    &self.headers,
                    CancellationToken::new(),
                )
                .await;
            output(result).unwrap_or_else(|error| panic!("search: {error}"))
        }
    }
    fn leg<'a>(value: &'a Value, kind: &str, scope: &str) -> &'a Value {
        value["legs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|leg| leg["kind"] == kind && leg["scope"] == scope)
            .unwrap_or_else(|| panic!("{kind}/{scope} in {value}"))
    }
    fn kinds(value: &Value) -> Vec<(String, String)> {
        let mut kinds: Vec<_> = value["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| {
                (
                    hit["kind"].as_str().unwrap().to_owned(),
                    hit["scope"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        kinds.sort();
        kinds.dedup();
        kinds
    }

    /// One Root search reaches every record kind through the real handlers, falls back to
    /// words where no model is installed, and bounds and buckets by date.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn root_search_merges_every_kind_and_degrades_without_a_model() {
        let root = root(&READ_ALL);
        let (session, memory) = root.seed().await;
        let words = root.search(json!({"text":"retry","mode":"fts"})).await;
        assert_eq!(words["legs"].as_array().unwrap().len(), 8, "{words}");
        for (kind, scope) in [
            ("session", "project"),
            ("memory", "project"),
            ("memory", "user"),
            ("answer", "user"),
        ] {
            assert_eq!(
                leg(&words, kind, scope)["status"],
                "ok",
                "{kind}/{scope}: {words}"
            );
            assert!(
                kinds(&words).contains(&(kind.into(), scope.into())),
                "{kind}/{scope}: {words}"
            );
        }
        let hits = words["hits"].as_array().unwrap();
        let ids: Vec<_> = hits.iter().map(|hit| hit["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&session.as_str()) && ids.contains(&memory.as_str()));
        let project = hits
            .iter()
            .find(|hit| hit["id"] == memory.as_str())
            .unwrap();
        assert_eq!(project["version"], root.fixture.projects[0].2.version());
        assert!(
            project["updated_at"].as_str().unwrap().ends_with('Z'),
            "{project}"
        );
        let scores: Vec<f64> = hits
            .iter()
            .map(|hit| hit["score"].as_f64().unwrap())
            .collect();
        assert!(
            scores.windows(2).all(|pair| pair[0] >= pair[1]),
            "{scores:?}"
        );
        assert_eq!(words["total"], hits.len());

        // Hybrid without an embedding model: the record legs fall back to words.
        let hybrid = root.search(json!({"text":"retry"})).await;
        assert_eq!(hybrid["mode"], "hybrid");
        for (kind, scope) in [
            ("memory", "project"),
            ("memory", "user"),
            ("answer", "user"),
        ] {
            assert_eq!(leg(&hybrid, kind, scope)["status"], "degraded", "{hybrid}");
            assert!(
                kinds(&hybrid).contains(&(kind.into(), scope.into())),
                "{hybrid}"
            );
        }
        assert_eq!(
            leg(&hybrid, "task", "project")["status"],
            "degraded",
            "{hybrid}"
        );
        // Sessions match their titles, whatever the mode.
        assert_eq!(
            leg(&hybrid, "session", "project")["status"],
            "ok",
            "{hybrid}"
        );

        // Dates: today keeps the records, an old window none; a timeline buckets them by day.
        let today = jiff::Timestamp::now().strftime("%Y-%m-%d").to_string();
        let timeline = root
            .search(
                json!({"text":"retry","mode":"fts","since":today,"sort":"timeline",
                "kinds":["session","memory","answer"]}),
            )
            .await;
        assert_eq!(timeline["timeline"]["period"], "day", "{timeline}");
        let buckets = timeline["timeline"]["buckets"].as_array().unwrap();
        assert_eq!(buckets.len(), 1, "{timeline}");
        assert_eq!(buckets[0]["key"], today.as_str());
        assert_eq!(
            buckets[0]["count"],
            timeline["hits"].as_array().unwrap().len()
        );
        assert!(timeline["timeline"].get("undated").is_none());
        assert_eq!(timeline["legs"].as_array().unwrap().len(), 5, "{timeline}");
        let old = root
            .search(json!({"text":"retry","mode":"fts","until":"2001-01-01"}))
            .await;
        assert_eq!(old["total"], 0, "{old}");
        let user = root
            .search(json!({"text":"retry","mode":"fts","scope":"user"}))
            .await;
        assert_eq!(
            kinds(&user),
            [
                ("answer".into(), "user".into()),
                ("memory".into(), "user".into())
            ]
        );
        let invalid = root
            .fixture
            .server
            .unified_search(
                json!({"text":"retry","since":"tomorrow"})
                    .as_object()
                    .unwrap()
                    .clone(),
                root.selected.clone(),
                &root.headers,
                CancellationToken::new(),
            )
            .await;
        assert_eq!(invalid.is_error, Some(true));
        assert!(
            output(invalid)
                .unwrap_err()
                .to_string()
                .contains("invalid_since")
        );
    }

    /// A credential without a module's read permission gets that leg skipped, and personal
    /// legs need `ReadUser`; the legs it may read still answer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn root_search_skips_legs_the_caller_may_not_read() {
        let root = root(&[
            Permission::Read(Module::Task),
            Permission::Read(Module::Knowledge),
            Permission::WriteTask,
            Permission::CoordinateTask,
        ]);
        let selection = root.selected.selection().unwrap();
        let saved = root
            .fixture
            .server
            .call_task_with(
                "save",
                selection,
                json!({"kind":"session","title":"Retry policy rollout",
                    "description":"d","strategy":"s"})
                .as_object()
                .unwrap()
                .clone(),
                &root.headers,
                CancellationToken::new(),
            )
            .await;
        assert_ne!(saved.is_error, Some(true), "{saved:?}");
        let value = root.search(json!({"text":"retry","mode":"fts"})).await;
        for (kind, scope) in [
            ("memory", "project"),
            ("memory", "user"),
            ("answer", "project"),
            ("answer", "user"),
            ("ast", "project"),
        ] {
            let report = leg(&value, kind, scope);
            assert_eq!(report["status"], "skipped", "{kind}/{scope}: {value}");
            assert_eq!(report["reason"], "permission", "{kind}/{scope}: {value}");
        }
        assert_eq!(leg(&value, "session", "project")["status"], "ok", "{value}");
        assert_eq!(kinds(&value), [("session".into(), "project".into())]);
    }
}
