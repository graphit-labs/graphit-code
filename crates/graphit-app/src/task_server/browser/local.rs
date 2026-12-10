//! Local desktop reads by the installation owner or an active Local profile.
use super::*;

impl TaskServer {
    /// Each active session's progress summary and next step, so a Now card needs no
    /// further request. They come from the session heads, the same read Broker mode's
    /// Now uses. Without Task read, or when that read fails, the cards carry none.
    async fn add_next_steps(
        &self,
        value: &mut Value,
        paths: &ProjectPaths,
        principal: &Principal,
        original: &RequestContext<'_>,
    ) {
        use graphit_records::task_protocol::{ReadRequest, ReadResponse};
        if authorize(principal, Permission::Read(Module::Task)).is_err() {
            return;
        }
        let Some(items) = value
            .pointer_mut("/snapshot/sections/sessions/items")
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        let Ok(ReadResponse::SessionHeads(heads)) = execute_task_read(
            &self.0,
            paths,
            ReadRequest::SessionHeads,
            original,
            principal,
            None,
        )
        .await
        else {
            return;
        };
        for item in items {
            let Some(head) = heads.items.iter().find(|head| item["id"] == json!(head.id)) else {
                continue;
            };
            item["progress_summary"] = json!(head.progress_summary);
            item["next_step"] = json!(head.next_step);
        }
    }
    pub(crate) async fn read_local(
        &self,
        arguments: Arguments,
        operation: &str,
        caller: &Principal,
        original: &RequestContext<'_>,
    ) -> Result<BrowserReadOutput, ReadFailure> {
        let fail = |code| ReadFailure::task(Failure::new(code));
        let denied = |e| ReadFailure::task(Failure::auth(e));
        let snapshot = self.record_snapshot()?;
        let module = if operation.starts_with("memory_") {
            Module::Memory
        } else if operation.starts_with("knowledge_") {
            Module::Knowledge
        } else if operation.starts_with("mesh_") {
            Module::Ast
        } else {
            Module::Task
        };
        if operation == "contexts" {
            if arguments.input.is_some()
                || arguments.selection.project_dir.is_some()
                || arguments.selection.project_id.is_some()
                || arguments.selection.project_version.is_some()
            {
                return Err(fail("invalid_arguments"));
            }
            let mut contexts = Vec::new();
            let mut current = None;
            for (index, (paths, id, version)) in snapshot.projects.iter().enumerate() {
                if !self
                    .0
                    .live_projects
                    .is_active(paths, *id, version)
                    .map_err(|_| fail("selection_unavailable"))?
                {
                    continue;
                }
                let project = PublicationScope::project(paths, *id)
                    .map_err(|_| fail("selection_unavailable"))?;
                let admission = caller
                    .with_project(ProjectSelection {
                        scope: &project,
                        version,
                    })
                    .map_err(denied)?;
                authorize(&admission, Permission::Read(module)).map_err(denied)?;
                if contexts.len() >= self.0.policy.content.max_collection_entries {
                    return Err(fail("response_limit"));
                }
                if snapshot.current == Some(index) {
                    current = Some(contexts.len());
                }
                contexts.push(json!({"project_dir":paths.root(),"project_id":id,"project_version":version.version()}));
            }
            let names = crate::live_project_selections::project_names(
                snapshot.projects.iter(),
                original.snapshot(),
            )
            .map_err(|_| fail("selection_unavailable"))?;
            let value = json!({"current":current.and_then(|i|contexts.get(i)),"contexts":contexts,"projects":names});
            self.check_browser_response(&value)?;
            return Ok(BrowserReadOutput::Json(value));
        }
        if operation == "now_snapshot"
            && (arguments.input.is_some()
                || arguments.selection.project_id.is_none()
                || arguments.selection.project_dir.is_none()
                || arguments.selection.project_version.is_none())
        {
            return Err(fail("invalid_selection"));
        }
        let selected = arguments
            .selection
            .select_read(&snapshot.projects, snapshot.current.unwrap_or(0))
            .map_err(fail)?;
        let (paths, id, version) = snapshot
            .projects
            .get(selected)
            .ok_or_else(|| fail("selection_unavailable"))?;
        if !self
            .0
            .live_projects
            .is_active(paths, *id, version)
            .map_err(|_| fail("selection_unavailable"))?
        {
            return Err(fail("selection_unavailable"));
        }
        let project =
            PublicationScope::project(paths, *id).map_err(|_| fail("selection_unavailable"))?;
        let principal = caller
            .with_project(ProjectSelection {
                scope: &project,
                version,
            })
            .map_err(denied)?;
        let selection = codec::AdmittedSelection {
            project_dir: graphit_core::native_path::NativePath::new(paths.root().to_owned())
                .map_err(|_| fail("invalid_selection"))?,
            project_id: *id,
            project_version: version.version().to_owned(),
        };
        let input = arguments.input;
        if operation == "now_snapshot" {
            use graphit_daemon::project_now::{ProjectNowLimits, read_project_now};
            let batch_rows = self.0.policy.read.batch_rows;
            let limits = ProjectNowLimits {
                task: self.0.policy.read,
                memory: graphit_records::memory_store::MemoryHeadReadLimits { batch_rows },
                knowledge: graphit_data::knowledge_index::KnowledgeHeadReadLimits {
                    max_slug_bytes: std::num::NonZeroUsize::new(
                        self.0.policy.content.max_scalar_bytes,
                    )
                    .ok_or_else(|| fail("invalid_arguments"))?,
                    batch_rows,
                },
            };
            let snapshot = read_project_now(&principal, original, limits)
                .await
                .map_err(|_| fail("activity_unavailable"))?;
            let mut value = json!({"selection": selection, "snapshot": snapshot});
            self.add_next_steps(&mut value, paths, &principal, original)
                .await;
            self.check_browser_response(&value)?;
            return Ok(BrowserReadOutput::Json(value));
        }
        if operation == "index_status" || operation == "index_run" {
            let input = serde_json::from_value(input.ok_or_else(|| fail("invalid_arguments"))?)
                .map_err(|_| fail("invalid_arguments"))?;
            let key = graphit_daemon::supervisor::SupervisionKey {
                id: *id,
                checkout: paths.root().to_owned(),
                version: version.version().to_owned(),
            };
            let resources = self.memory_model().ok().flatten();
            let value = crate::index_control::query(
                &self.0.indices,
                &key,
                operation == "index_run",
                input,
                &principal,
                original,
                &self.0.policy,
                resources.as_deref(),
            )
            .await
            .map_err(ReadFailure::native)?;
            return Ok(BrowserReadOutput::Json(value));
        }

        if operation.starts_with("mesh_") {
            let value = self.local_mesh(
                operation,
                input,
                &snapshot.projects,
                selected,
                caller,
                &principal,
                original,
            )?;
            self.check_browser_response(&value)?;
            return Ok(BrowserReadOutput::Json(value));
        }
        if operation.starts_with("memory_") {
            let query: crate::foreground_memory::Query =
                serde_json::from_value(input.ok_or_else(|| fail("invalid_arguments"))?)
                    .map_err(|_| fail("invalid_arguments"))?;
            if let crate::foreground_memory::Query::Dream(input) = query {
                authorize(&principal, Permission::WriteMemory).map_err(denied)?;
                let result = Box::pin(crate::foreground_memory::dream::apply(
                    original.snapshot(),
                    &principal,
                    &self.0.policy,
                    input,
                ))
                .await;
                if result.is_ok() {
                    TaskServer::wake_embeddings(&self.0, paths, *id, version);
                }
                return result
                    .map(|output| {
                        BrowserReadOutput::Json(serde_json::to_value(output).unwrap_or_default())
                    })
                    .map_err(ReadFailure::memory);
            }
            if let crate::foreground_memory::Query::Mutation(input) = query {
                authorize(&principal, Permission::WriteMemory).map_err(denied)?;
                let result = Box::pin(crate::foreground_memory::mutation::project(
                    original.snapshot(),
                    &principal,
                    &self.0.policy,
                    *input,
                ))
                .await;
                if result.is_ok()
                    || result.as_ref().is_err_and(|error| {
                        matches!(
                            error,
                            graphit_records::memory_store::MemoryStoreError::Confirmed { .. }
                        )
                    })
                {
                    TaskServer::wake_embeddings(&self.0, paths, *id, version);
                }
                return result
                    .map(BrowserReadOutput::MemoryWrite)
                    .map_err(ReadFailure::memory);
            }
            authorize(&principal, Permission::Read(module)).map_err(denied)?;
            let admission = &principal;
            let bytes = match query {
                crate::foreground_memory::Query::Search(input) => {
                    let resources = self.memory_model().map_err(|_| fail("model_failure"))?;
                    Box::pin(crate::foreground_memory::search::project(
                        original,
                        admission,
                        &self.0.policy,
                        &selection,
                        input,
                        resources.as_deref(),
                    ))
                    .await
                    .map_err(ReadFailure::memory_search)?
                }
                query => Box::pin(crate::foreground_memory::read(
                    original.snapshot(),
                    admission,
                    &self.0.policy,
                    &selection,
                    query,
                ))
                .await
                .map_err(ReadFailure::memory)?,
            };
            return Ok(BrowserReadOutput::Encoded(bytes));
        }
        authorize(&principal, Permission::Read(module)).map_err(denied)?;
        let admission = principal;
        if operation == "task_references" || operation == "knowledge_references" {
            let value = crate::role_tool_server::references::read_admitted(
                &admission,
                operation == "knowledge_references",
                input,
                original,
                self.0.policy.read,
                crate::foreground_knowledge::limits(&self.0.policy)
                    .map_err(|error| ReadFailure::knowledge(error.into()))?,
            )
            .await
            .map_err(ReadFailure::native)?;
            return Ok(BrowserReadOutput::Json(value));
        }
        if operation == "knowledge_list" || operation == "knowledge_lint" {
            let query = serde_json::from_value(input.ok_or_else(|| fail("invalid_arguments"))?)
                .map_err(|_| fail("invalid_arguments"))?;
            let value = crate::knowledge_catalogue::read(
                original.snapshot(),
                &admission,
                &self.0.policy,
                query,
                json!({"project_id":id,"project_version":version.version()}),
            )
            .await
            .map_err(ReadFailure::knowledge)?;
            return Ok(BrowserReadOutput::Json(value));
        }
        let output = if operation.starts_with("knowledge_") {
            let query = serde_json::from_value(input.ok_or_else(|| fail("invalid_arguments"))?)
                .map_err(|_| fail("invalid_arguments"))?;
            let resources = self.memory_model().map_err(|_| fail("model_failure"))?;
            let context = crate::foreground_knowledge::search::BrowserSearchContext {
                server: self,
                auth: &self.0.auth,
                project: paths,
                verifiers: self.0.native_verifiers.as_deref(),
            };
            BrowserReadOutput::Encoded(
                crate::foreground_knowledge::read(
                    original,
                    &admission,
                    &self.0.policy,
                    &selection,
                    query,
                    resources.as_deref(),
                    &context,
                )
                .await
                .map_err(ReadFailure::knowledge)?,
            )
        } else {
            let Operation::Read(query) = Operation::parse(operation, false, input).map_err(fail)?
            else {
                unreachable!()
            };
            let semantic = query.semantic();
            let service = if semantic {
                crate::embedding_service::search_service(self.0.auth.issuer(), &admission)
                    .map_err(|_| fail("authentication_or_permission_denied"))?
            } else {
                None
            };
            let value = bounded_value(
                execute_task_read(
                    &self.0,
                    paths,
                    query,
                    original,
                    &admission,
                    service.as_ref(),
                )
                .await
                .map_err(ReadFailure::task)?,
                self.0.policy.content.max_output_bytes,
            )
            .map_err(|_| fail("response_limit"))?;
            BrowserReadOutput::Json(value)
        };
        original
            .check()
            .map_err(|_| fail("request_cancelled_or_expired"))?;
        if self.0.stop.is_cancelled() {
            return Err(fail("stopped"));
        }
        Ok(output)
    }
}
