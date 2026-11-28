//! Conversation continuation over any stream-JSON CLI; borrows the actual
//! Incoming USER and PROJECT admissions.
use super::super::knowledge_ask::stream::ProgressEvent;
use super::*;
use crate::{
    knowledge_ask_service::{AskService, StreamCli},
    knowledge_conversation::ConversationDecisionGuard,
    knowledge_question::{DocumentaryQuestionContent, check_read, prepare_documentary_question},
};
use graphit_ai::{
    cli_stream::{StreamSink, run_stream},
    cli_stream_wire::StreamEvent,
};
use graphit_auth::{ProjectReadAdmission, UserKnowledgeReadAdmission, UserKnowledgeWriteAdmission};
use std::{marker::PhantomData, path::Path};

pub(super) struct Invocation<'a, 'user, 'project> {
    pub service: &'a AskService,
    pub original: &'a RequestContext<'user>,
    pub project: &'a ProjectReadAdmission<'project>,
    pub user_read: &'a UserKnowledgeReadAdmission<'user>,
    pub user_write: &'a UserKnowledgeWriteAdmission<'user>,
    pub stop: &'a CancellationToken,
    pub store: &'a KnowledgeConversationStore,
    pub creating: bool,
    pub conversation_id: &'a str,
    pub model: &'a str,
    pub query: &'a str,
    pub selected_slugs: &'a [String],
    pub instruction: &'a str,
    pub cwd: &'a Path,
    pub project_id: String,
    pub project_version: &'a str,
    pub progress: knowledge_ask::ProgressSink<'static>,
}
pub(super) async fn execute<P: StreamCli>(input: Invocation<'_, '_, '_>) -> CallToolResult {
    let slugs: Vec<_> = input.selected_slugs.iter().map(String::as_str).collect();
    let prepared = match prepare_documentary_question(
        input.original.snapshot(),
        input.project,
        input.query,
        &slugs,
        input.model,
        input.service.policy.completion.max_model_id_bytes,
        input.service.policy.question,
        input.instruction,
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(error) => return failure(&error.to_string()),
    };
    let Some(documents) = prepared.documents() else {
        let response = match prepared.into_execution() {
            Ok(DocumentaryQuestionContent::Empty(empty)) => knowledge_ask::terminal(empty),
            Ok(_) => unreachable!(),
            Err(error) => failure(&error.to_string()),
        };
        return if input.user_read.recheck().is_ok()
            && input.user_write.recheck().is_ok()
            && check_read(input.original.snapshot(), input.project).is_ok()
            && !input.stop.is_cancelled()
        {
            response
        } else {
            knowledge_ask::denied()
        };
    };
    let metadata = ConversationBinding {
        provider: P::PROVIDER.into(),
        engine: P::ENGINE,
        model: input.model.into(),
        program: input.service.program().to_owned(),
        project_id: input.project_id,
        project_version: input.project_version.into(),
        sources: documents
            .iter()
            .map(|d| ConversationSource {
                slug: d.slug.clone(),
                source_path: d.source_path.clone(),
                physical_digest: d.physical_digest.map(|d| *d.as_bytes()),
                compilation_digest: *d.compilation_digest.as_bytes(),
                recipe: d.recipe.clone(),
                fallback_title: d.recipe_parameters.fallback_title.clone(),
                kind_on_absent: d.recipe_parameters.kind_on_absent.clone(),
                max_summary_bytes: d.recipe_parameters.max_summary_bytes,
            })
            .collect(),
    };
    let content = match prepared.into_execution() {
        Ok(content) => content,
        Err(error) => return failure(&error.to_string()),
    };
    let DocumentaryQuestionContent::Ready {
        documents, prompt, ..
    } = content
    else {
        unreachable!()
    };
    let mut sink = Sink::<P> {
        original: input.original.snapshot(),
        project: input.project,
        user_read: input.user_read,
        user_write: input.user_write,
        stop: input.stop,
        custody: None,
        initialized: false,
        progress: input.progress,
        protocol: PhantomData,
    };
    if sink.check().is_err() {
        return failure("Knowledge conversation authorization changed before execution");
    }
    let host = match input.service.host() {
        Ok(host) => host,
        Err(error) => return failure(&format!("Knowledge conversation host: {:?}", error.kind())),
    };
    let (mut request, prompt_file) = match P::request(input.service, input.cwd, input.model, prompt)
    {
        Ok(launch) => launch,
        Err(error) => return failure(&format!("{}: {:?}", P::INPUT_ERROR, error.kind())),
    };
    let turn = match if input.creating {
        input
            .store
            .begin_create(input.conversation_id, metadata, input.original.snapshot())
    } else {
        input
            .store
            .begin_turn(input.conversation_id, &metadata, input.original.snapshot())
    } {
        Ok(turn) => turn,
        Err(error) => return failure(&error.to_string()),
    };
    let custody = input.service.hold_conversation_turn(turn);
    let mut decision = ConversationDecisionGuard::new(Arc::clone(&custody));
    if let Err(error) = P::configure(
        &custody,
        &mut request,
        prompt_file,
        input.original.snapshot(),
    ) {
        custody.release_unsubmitted();
        decision.decided();
        return failure(&error.to_string());
    }
    if sink.check().is_err() {
        custody.release_unsubmitted();
        decision.decided();
        return failure(
            "Knowledge conversation authorization changed while waiting for USER writer",
        );
    }
    sink.custody = Some(Arc::clone(&custody));
    decision.submitted();
    let mut execution = run_stream::<P, _>(
        input.original.snapshot(),
        &host,
        request,
        input.service.stream_limits(),
        &mut sink,
    )
    .await;
    // No projection or await may precede transfer of the actual Process receipt.
    match &mut execution {
        Ok(receipt) => custody.retain_stream(receipt),
        Err(error) => custody.retain_stream(error.receipt_mut()),
    }
    if let Err(error) = &execution {
        custody.release_pre_submit_stream_failure(error);
    }
    let allowed = execution.is_ok() && sink.check().is_ok();
    let persistence = custody.finish(input.original.snapshot(), allowed);
    decision.decided();
    let answer = match &execution {
        Ok(receipt) => Ok(receipt.answer()),
        Err(error) => Err(format!("{:?}", error.reason())),
    };
    input.service.reap().await;
    deliver_turn(
        knowledge_ask::answered(answer, &documents),
        persistence,
        sink.check().is_ok(),
    )
}
struct Sink<'a, 'user, 'project, P> {
    original: &'a Arc<graphit_core::file_io::SnapshotContext>,
    project: &'a ProjectReadAdmission<'project>,
    user_read: &'a UserKnowledgeReadAdmission<'user>,
    user_write: &'a UserKnowledgeWriteAdmission<'user>,
    stop: &'a CancellationToken,
    custody: Option<Arc<ConversationCustodyEntry>>,
    initialized: bool,
    progress: knowledge_ask::ProgressSink<'static>,
    protocol: PhantomData<fn() -> P>,
}
impl<P> Sink<'_, '_, '_, P> {
    fn check(&self) -> Result<(), SinkFailure> {
        if self.stop.is_cancelled() {
            return Err(SinkFailure::Closed);
        }
        self.user_read.recheck().map_err(|_| SinkFailure::Closed)?;
        self.user_write.recheck().map_err(|_| SinkFailure::Closed)?;
        check_read(self.original, self.project).map_err(|_| SinkFailure::Closed)
    }
}
impl<P: StreamCli> StreamSink<P> for Sink<'_, '_, '_, P> {
    async fn push<'a, 'e>(
        &'a mut self,
        event: &'a StreamEvent<'e, P::Data<'e>>,
        original: &'a graphit_core::file_io::SnapshotContext,
    ) -> Result<(), SinkFailure> {
        if !std::ptr::eq(self.original.as_ref(), original) {
            return Err(SinkFailure::Closed);
        }
        self.check()?;
        match P::session(&event.data) {
            Some(id) => {
                let custody = self
                    .custody
                    .as_ref()
                    .expect("turn held before native execution");
                if !P::observe_session(custody, id, self.original) {
                    return Err(SinkFailure::ConsumerFailed);
                }
                self.initialized = true;
            }
            None if P::INIT_FIRST && !self.initialized => {
                return Err(SinkFailure::ConsumerFailed);
            }
            None => {}
        }
        self.progress
            .emit(&ProgressEvent::<P>::new(event.native), original)
            .await?;
        self.check()
    }
}
