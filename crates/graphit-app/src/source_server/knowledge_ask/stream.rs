//! One-shot Ask over any stream-JSON CLI with the real borrowed PROJECT admission
//! and Process custody.
use super::*;
use crate::{
    knowledge_ask_service::{AskService, StreamCli},
    knowledge_question::{DocumentaryQuestionContent, PreparedDocumentaryQuestion, check_read},
};
use graphit_ai::{
    cli_stream::{StreamSink, run_stream},
    cli_stream_wire::StreamEvent,
};
use graphit_auth::ProjectReadAdmission;
use std::{marker::PhantomData, path::Path, sync::Arc};

pub(super) async fn execute<P: StreamCli>(
    service: &AskService,
    original: &RequestContext<'_>,
    admission: &ProjectReadAdmission<'_>,
    cwd: &Path,
    input: &crate::foreground_knowledge::ask::Input,
    prepared: PreparedDocumentaryQuestion<'_, '_, '_>,
    progress: &mut ProgressSink<'_>,
) -> CallToolResult {
    let content = match prepared.into_execution() {
        Ok(content) => content,
        Err(error) => return failure(&error.to_string()),
    };
    let DocumentaryQuestionContent::Ready {
        documents, prompt, ..
    } = content
    else {
        let DocumentaryQuestionContent::Empty(empty) = content else {
            unreachable!()
        };
        return terminal(empty);
    };
    if let Err(error) = check_read(original.snapshot(), admission) {
        return failure(&error.to_string());
    }
    let (request, prompt_file) = match P::request(service, cwd, &input.model, prompt) {
        Ok(launch) => launch,
        Err(error) => return failure(&format!("{}: {:?}", P::INPUT_ERROR, error.kind())),
    };
    if prompt_file.is_some()
        && let Err(error) = check_read(original.snapshot(), admission)
    {
        return failure(&error.to_string());
    }
    let host = match service.host() {
        Ok(host) => host,
        Err(error) => return failure(&format!("Knowledge Ask host: {:?}", error.kind())),
    };
    let mut sink = AuthoritySink::<P> {
        original: original.snapshot(),
        admission,
        progress,
        protocol: PhantomData,
    };
    let execution = run_stream::<P, _>(
        original.snapshot(),
        &host,
        request,
        service.stream_limits(),
        &mut sink,
    )
    .await;
    drop(prompt_file);
    service.reap().await;
    let answer = match &execution {
        Ok(receipt) => Ok(receipt.answer()),
        Err(error) => Err(format!("{:?}", error.reason())),
    };
    match check_read(original.snapshot(), admission) {
        Ok(()) => answered(answer, &documents),
        Err(_) => denied(),
    }
}
struct AuthoritySink<'a, 'admission, 'sink, P> {
    original: &'a Arc<SnapshotContext>,
    admission: &'a ProjectReadAdmission<'admission>,
    progress: &'a mut ProgressSink<'sink>,
    protocol: PhantomData<fn() -> P>,
}
impl<P: StreamCli> StreamSink<P> for AuthoritySink<'_, '_, '_, P> {
    async fn push<'a, 'e>(
        &'a mut self,
        event: &'a StreamEvent<'e, P::Data<'e>>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        if !std::ptr::eq(self.original.as_ref(), original) {
            return Err(SinkFailure::Closed);
        }
        check_read(self.original, self.admission).map_err(|_| SinkFailure::Closed)?;
        self.progress
            .emit(&ProgressEvent::<P>::new(event.native), original)
            .await?;
        check_read(self.original, self.admission).map_err(|_| SinkFailure::Closed)
    }
}
/// The byte-preserved native event, tagged with its provider.
pub(in crate::source_server) struct ProgressEvent<'a, P> {
    native: &'a serde_json::value::RawValue,
    protocol: PhantomData<fn() -> P>,
}
impl<'a, P> ProgressEvent<'a, P> {
    pub(in crate::source_server) fn new(native: &'a serde_json::value::RawValue) -> Self {
        Self {
            native,
            protocol: PhantomData,
        }
    }
}
impl<P: StreamCli> Serialize for ProgressEvent<'_, P> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("provider", P::PROVIDER)?;
        map.serialize_entry("event", self.native)?;
        map.end()
    }
}
