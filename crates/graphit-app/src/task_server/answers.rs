//! Answer operations for local callers (runtime or Local profile key) and signed-in Web users.
use super::*;
use crate::foreground_answers::{self as answers, Admission, Env, Failure, Query, Scope};
use graphit_auth::broker::project_access::BrokerProjectAccess;
use graphit_records::answer_store::model::AnswerOrigin;

/// Serves a signed-in Web user's read tools to an Answer refinement in the given project.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) type RefineTools = Box<
    dyn FnOnce(crate::knowledge_live::ProjectSelection) -> Box<dyn crate::answer_refine::ToolBridge>
        + Send,
>;

/// The selected project instance, when the request names one or uses the current project.
struct Selected {
    paths: ProjectPaths,
    id: ProjectId,
    version: VersionContext,
}

impl TaskServer {
    fn answer_project(
        &self,
        selection: &request::Selection,
        required: bool,
    ) -> Result<Option<Selected>, Failure> {
        let unavailable = |code| Failure::new(StatusCode::NOT_FOUND, code);
        let snapshot = match self.0.live_projects.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) if !required => return Ok(None),
            Err(_) => return Err(unavailable("selection_unavailable")),
        };
        let Some(current) = snapshot
            .current
            .or((!snapshot.projects.is_empty()).then_some(0))
        else {
            return if required {
                Err(unavailable("selection_unavailable"))
            } else {
                Ok(None)
            };
        };
        let index = match selection.select_read(&snapshot.projects, current) {
            Ok(index) => index,
            Err(_) if !required => return Ok(None),
            Err(code) => return Err(unavailable(code)),
        };
        let (paths, id, version) = &snapshot.projects[index];
        if !self
            .0
            .live_projects
            .is_active(paths, *id, version)
            .unwrap_or(false)
        {
            return if required {
                Err(unavailable("selection_unavailable"))
            } else {
                Ok(None)
            };
        }
        Ok(Some(Selected {
            paths: paths.clone(),
            id: *id,
            version: version.clone(),
        }))
    }

    fn answer_env<'a>(
        &'a self,
        original: &'a RequestContext<'a>,
        model: Option<&'a crate::foreground_memory_jobs::MemoryJobResources>,
        origin: AnswerOrigin,
    ) -> Env<'a> {
        Env {
            original,
            policy: &self.0.policy,
            model,
            origin,
        }
    }

    /// One Answer operation by a local caller. `user` is the caller in its USER scope (after
    /// any Broker verification); share operations use it for the project too, so both
    /// admissions name the same caller.
    pub(crate) async fn local_answer(
        &self,
        arguments: Arguments,
        operation: &str,
        scope: Scope,
        caller: &Principal,
        user: Option<Principal>,
        origin: AnswerOrigin,
        original: &RequestContext<'_>,
    ) -> Result<Value, Failure> {
        let query = Query::parse(operation, arguments.input.unwrap_or(Value::Null))
            .map_err(|code| Failure::new(StatusCode::BAD_REQUEST, code))?;
        let both = matches!(
            query,
            Query::Share(_) | Query::Unshare(_) | Query::Shares(_)
        );
        let required =
            scope == Scope::Project || matches!(query, Query::Share(_) | Query::Unshare(_));
        let selected = if scope == Scope::Project || both {
            self.answer_project(&arguments.selection, required)?
        } else {
            None
        };
        let base = match (&user, both) {
            (Some(user), true) => user,
            _ => caller,
        };
        let project = selected
            .as_ref()
            .map(|selected| {
                let scope = PublicationScope::project(&selected.paths, selected.id)
                    .map_err(|_| Failure::new(StatusCode::NOT_FOUND, "selection_unavailable"))?;
                Ok::<_, Failure>(base.with_project(ProjectSelection {
                    scope: &scope,
                    version: &selected.version,
                })?)
            })
            .transpose()?;
        let admission = Admission::Ready {
            user: Some(Box::new(user.unwrap_or_else(|| caller.clone()))),
            project: project.map(Box::new),
        };
        let model = self.memory_model().ok().flatten();
        let env = self.answer_env(original, model.as_deref(), origin);
        let outcome = Box::pin(answers::execute(&admission, scope, query, &env)).await?;
        if outcome.project_write
            && let Some(selected) = &selected
        {
            TaskServer::wake_embeddings(&self.0, &selected.paths, selected.id, &selected.version);
        }
        if let Some(writer) = outcome.user_write {
            self.wake_user_answer_embeddings(writer).await;
        }
        Ok(outcome.value)
    }

    /// One Answer operation by a signed-in Web user; the Broker decides each project access.
    pub(crate) async fn broker_answer(
        &self,
        arguments: Arguments,
        operation: &str,
        scope: Scope,
        web: &Principal,
        backend: &BrokerProjectAccess,
        original: &RequestContext<'_>,
    ) -> Result<Value, Failure> {
        let query = Query::parse(operation, arguments.input.unwrap_or(Value::Null))
            .map_err(|code| Failure::new(StatusCode::BAD_REQUEST, code))?;
        let both = matches!(
            query,
            Query::Share(_) | Query::Unshare(_) | Query::Shares(_)
        );
        let required =
            scope == Scope::Project || matches!(query, Query::Share(_) | Query::Unshare(_));
        let selected = if scope == Scope::Project || both {
            self.answer_project(&arguments.selection, required)?
        } else {
            None
        };
        let project = selected
            .as_ref()
            .map(|selected| {
                PublicationScope::project(&selected.paths, selected.id)
                    .map(|scope| Box::new((scope, selected.version.clone())))
                    .map_err(|_| Failure::new(StatusCode::NOT_FOUND, "selection_unavailable"))
            })
            .transpose()?;
        let admission = Admission::Broker {
            web,
            issuer: self.0.auth.issuer(),
            backend,
            project,
        };
        let model = self.memory_model().ok().flatten();
        let env = self.answer_env(original, model.as_deref(), AnswerOrigin::Ui);
        let outcome = Box::pin(answers::execute(&admission, scope, query, &env)).await?;
        if outcome.project_write
            && let Some(selected) = &selected
        {
            TaskServer::wake_embeddings(&self.0, &selected.paths, selected.id, &selected.version);
        }
        if let Some(writer) = outcome.user_write {
            self.wake_user_answer_embeddings(writer).await;
        }
        Ok(outcome.value)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl TaskServer {
    /// Start, or rejoin by its turn id, one Answer refinement by a local caller. `user` is the
    /// caller in its USER scope (after any Broker verification). The agent runs with the
    /// launch local Live uses, in the selected project's checkout.
    pub(crate) async fn local_refine(
        &self,
        arguments: Arguments,
        caller: &Principal,
        user: Option<Principal>,
        original: &RequestContext<'_>,
    ) -> Result<Arc<crate::answer_refine::Job>, Failure> {
        let request = crate::answer_refine::Request::parse(arguments.input)?;
        let project = request.scope == Scope::Project;
        let selected = self.answer_project(&arguments.selection, project)?;
        let admitted = match (&selected, project) {
            (Some(selected), true) => {
                let scope = PublicationScope::project(&selected.paths, selected.id)
                    .map_err(|_| Failure::new(StatusCode::NOT_FOUND, "selection_unavailable"))?;
                Some(Box::new(caller.with_project(ProjectSelection {
                    scope: &scope,
                    version: &selected.version,
                })?))
            }
            _ => None,
        };
        let admission = Admission::Ready {
            user: Some(Box::new(user.unwrap_or_else(|| caller.clone()))),
            project: admitted,
        };
        let mcp = self
            .0
            .project_configuration
            .read()
            .ok()
            .and_then(|configuration| configuration.clone())
            .map(|(installation, _)| crate::agent_service::local_mcp(&installation));
        let launch = crate::answer_refine::Launch::local(
            selected
                .as_ref()
                .map(|selected| selected.paths.root().to_owned()),
            mcp,
        )
        .map_err(|_| Failure::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        self.refine(request, &admission, selected, launch, original)
            .await
    }

    /// Start, or rejoin, one Answer refinement by a signed-in Web user; the Broker decides
    /// project access. With `tools`, the agent reads the selected project's Knowledge and the
    /// user's Answers as that user; without them, or without a project, it works from the
    /// Answer in its job text.
    pub(crate) async fn broker_refine(
        &self,
        arguments: Arguments,
        web: &Principal,
        backend: &Arc<BrokerProjectAccess>,
        tools: Option<RefineTools>,
        original: &RequestContext<'_>,
    ) -> Result<Arc<crate::answer_refine::Job>, Failure> {
        let request = crate::answer_refine::Request::parse(arguments.input)?;
        let selected = if request.scope == Scope::Project {
            self.answer_project(&arguments.selection, true)?
        } else {
            None
        };
        // A USER Answer is read with the project the request names, or the current one.
        let read = match &selected {
            Some(selected) => Some(crate::knowledge_live::ProjectSelection {
                project_id: selected.id.to_string(),
                project_version: selected.version.version().to_owned(),
            }),
            None => self
                .answer_project(&arguments.selection, false)?
                .map(|selected| crate::knowledge_live::ProjectSelection {
                    project_id: selected.id.to_string(),
                    project_version: selected.version.version().to_owned(),
                }),
        };
        let project = selected
            .as_ref()
            .map(|selected| {
                PublicationScope::project(&selected.paths, selected.id)
                    .map(|scope| Box::new((scope, selected.version.clone())))
                    .map_err(|_| Failure::new(StatusCode::NOT_FOUND, "selection_unavailable"))
            })
            .transpose()?;
        let admission = Admission::Broker {
            web,
            issuer: self.0.auth.issuer(),
            backend,
            project,
        };
        let person = self.person(web, backend, original).await.map_err(|error| {
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, error.code()).with(error.to_string())
        })?;
        if let Some(refused) = self
            .agent()
            .ok()
            .flatten()
            .and_then(|agent| person.refused(agent.info().binding))
        {
            return Err(
                Failure::new(StatusCode::CONFLICT, crate::ai_keys::Unusable::CODE)
                    .with(refused.to_string()),
            );
        }
        let launch = match tools.zip(read) {
            Some((tools, project)) => crate::answer_refine::Launch::bridged(tools(project), person),
            None => crate::answer_refine::Launch::isolated(person),
        }
        .map_err(|_| Failure::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable"))?;
        self.refine(request, &admission, selected, launch, original)
            .await
    }

    /// The refinement `owner` (an actor id) started as `turn_id`.
    pub(crate) fn refine_job(
        &self,
        owner: &str,
        turn_id: &str,
    ) -> Option<Arc<crate::answer_refine::Job>> {
        self.0.refines.find(owner, turn_id)
    }

    async fn refine(
        &self,
        request: crate::answer_refine::Request,
        admission: &Admission<'_>,
        selected: Option<Selected>,
        launch: crate::answer_refine::Launch,
        original: &RequestContext<'_>,
    ) -> Result<Arc<crate::answer_refine::Job>, Failure> {
        let env = self.answer_env(original, None, AnswerOrigin::Ui);
        let agent = self.agent().ok().flatten();
        let prepared = Box::pin(crate::answer_refine::prepare(
            &self.0.refines,
            request,
            admission,
            &env,
            agent,
            launch,
        ))
        .await?;
        let job = prepared.job;
        let Some((writer, work)) = prepared.work else {
            return Ok(job);
        };
        let tasks = self.clone();
        let finished = Arc::clone(&job);
        let stop = self.0.stop.clone();
        let cancel = job.cancellation();
        let owned = async move {
            let mut work = work;
            tokio::select! {
                () = &mut work => {}
                () = stop.cancelled() => {
                    cancel.cancel();
                    work.await;
                }
            }
            // The refined corpus gets vectors for the new revision.
            match finished.written().map(|answer| answer.scope) {
                Some(graphit_records::answer_store::AnswerScope::User) => {
                    tasks.wake_user_answer_embeddings(writer).await;
                }
                Some(graphit_records::answer_store::AnswerScope::Project { .. }) => {
                    if let Some(selected) = &selected {
                        TaskServer::wake_embeddings(
                            &tasks.0,
                            &selected.paths,
                            selected.id,
                            &selected.version,
                        );
                    }
                }
                None => {}
            }
        };
        if !self.spawn_answer_job(owned).await {
            let failure = Failure::new(StatusCode::SERVICE_UNAVAILABLE, "stopped");
            job.abandon(failure.clone());
            return Err(failure);
        }
        Ok(job)
    }

    /// Keep `work` in the service's job set, unless the service stops. Callers may run inside
    /// that set (a native record job): shutdown holds the set while it joins, so never wait
    /// for it once stopping.
    async fn spawn_answer_job(
        &self,
        work: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> bool {
        tokio::select! {
            mut jobs = self.0.jobs.lock() => {
                while jobs.try_join_next().is_some() {}
                if self.0.stop.is_cancelled() {
                    false
                } else {
                    jobs.spawn(work);
                    true
                }
            }
            () = self.0.stop.cancelled() => false,
        }
    }

    /// Embed `writer`'s USER Answers in the background after it wrote one, when an embedding
    /// model serves this installation. Passes for one writer never overlap: a write during a
    /// pass asks for one more pass afterwards.
    pub(crate) async fn wake_user_answer_embeddings(&self, writer: Principal) {
        if !matches!(self.memory_model(), Ok(Some(_))) || self.0.stop.is_cancelled() {
            return;
        }
        let key = writer.actor().identifier().to_string();
        {
            let mut running = self
                .0
                .user_answer_embeddings
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(next) = running.get_mut(&key) {
                *next = Some(writer);
                return;
            }
            running.insert(key.clone(), None);
        }
        let tasks = self.clone();
        let pending = key.clone();
        let work = async move {
            let mut writer = writer;
            loop {
                tasks.embed_user_answers(&writer).await;
                let next = {
                    let mut running = tasks
                        .0
                        .user_answer_embeddings
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    match running.get_mut(&pending).and_then(Option::take) {
                        Some(next) if !tasks.0.stop.is_cancelled() => Some(next),
                        _ => {
                            running.remove(&pending);
                            None
                        }
                    }
                };
                match next {
                    Some(next) => writer = next,
                    None => break,
                }
            }
        };
        if !self.spawn_answer_job(work).await {
            self.0
                .user_answer_embeddings
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&key);
        }
    }

    /// One pass over `writer`'s USER Answers: vectors for the documents that lack them.
    async fn embed_user_answers(&self, writer: &Principal) {
        let Ok(Some(resources)) = self.memory_model() else {
            return;
        };
        if !self.user_answer_embeddings_enabled() {
            return;
        }
        let cancellation = Cancellation::default();
        let stop = self.0.stop.clone();
        let work = resources.index_user(
            writer,
            graphit_records::corpus::Corpus::Answer,
            &cancellation,
        );
        tokio::pin!(work);
        let result = tokio::select! {
            result = &mut work => result,
            () = stop.cancelled() => {
                cancellation.cancel();
                work.await
            }
        };
        match result {
            Ok(_) => {}
            // No embedding service serves this writer: Answers stay searchable by words.
            Err(error) if crate::embedding_service::unavailable(&error) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted && stop.is_cancelled() => {}
            Err(error) => tracing::warn!(%error, "USER Answer embedding failed"),
        }
    }

    /// Whether the installation embeds Answers: Embedding, Memory and Answer modules on (the
    /// installation's configuration, no project layer).
    fn user_answer_embeddings_enabled(&self) -> bool {
        let Some((installation, hook)) = self
            .0
            .project_configuration
            .read()
            .ok()
            .and_then(|configuration| configuration.clone())
        else {
            return true;
        };
        let original = Arc::new(graphit_core::file_io::SnapshotContext::new(
            Instant::now() + Duration::from_secs(10),
            Cancellation::default(),
        ));
        hook.selected_configuration(&installation, None, &original)
            .and_then(|config| graphit_core::module_settings::ModuleSettings::resolve(&config))
            .is_ok_and(|modules| {
                modules.enabled(Module::Embedding)
                    && modules.enabled(Module::Memory)
                    && modules.enabled(Module::Answer)
            })
    }
}
