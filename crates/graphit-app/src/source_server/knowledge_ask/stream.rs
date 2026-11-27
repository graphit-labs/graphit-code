//! One-shot Ask over any stream-JSON CLI with the real borrowed PROJECT admission
//! and Process custody.
use super::*;
use crate::{
    knowledge_ask_service::{AskService, StreamCli},
    knowledge_question::{DocumentaryQuestionContent, PreparedDocumentaryQuestion, check_read},
};
use graphit_ai::{
    cli_stream::{StreamReceipt, StreamSink, run_stream},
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
        generation,
        documents,
        prompt,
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
    let mut execution = run_stream::<P, _>(
        original.snapshot(),
        &host,
        request,
        service.stream_limits(),
        &mut sink,
    )
    .await;
    // Transfer actual Remaining before formatting an error or projecting any native data.
    match &mut execution {
        Ok(receipt) => service.retain_stream(receipt, prompt_file),
        Err(error) => service.retain_stream(error.receipt_mut(), prompt_file),
    }
    let (receipt, error) = match &execution {
        Ok(receipt) => (receipt, None),
        Err(error) => (error.receipt(), Some(format!("{:?}", error.reason()))),
    };
    let delivery = check_read(original.snapshot(), admission);
    let answer = delivery.as_ref().ok().and_then(|()| receipt.answer());
    let status = if error.is_some() {
        "failed"
    } else {
        match answer {
            Some(text) if text.trim().is_empty() => "empty_answer",
            Some(_) => "answer",
            None => "evidence_unavailable",
        }
    };
    let mut completion = json!({"status": status, "requested_model": input.model});
    if let Some(answer) = answer {
        completion["answer"] = json!(answer);
    }
    let mut value = receipt_value(receipt);
    P::project_ask(receipt, &mut value);
    value["completion"] = completion;
    let payload = json!({"status":status,"generation":generation_value(&generation),
        "provided_slugs":documents.iter().map(|document| document.slug.as_str()).collect::<Vec<_>>(),
        "execution_error":error,"receipt":value});
    let result = if error.is_some() {
        crate::mcp_output::typed_error(payload)
    } else {
        crate::mcp_output::typed(payload)
    };
    service.reap().await;
    match (delivery, check_read(original.snapshot(), admission)) {
        (Ok(()), Ok(())) => result,
        _ => delivery_denied(result, "ProjectDeliveryDenied"),
    }
}
/// The receipt projection shared by Ask and conversation turns.
pub(in crate::source_server) fn receipt_value<P: StreamCli>(receipt: &StreamReceipt<P>) -> Value {
    let counts = receipt.accepted();
    let mut value = json!({"provider":P::PROVIDER,"known_events":receipt.known_events(),
        "frames":receipt.frames(),
        "accepted":{"stdout":counts.stdout,"stderr":counts.stderr},
        "native_result_json":receipt.native_result_json()});
    if P::CLASSIFIED {
        value["classification"] = json!(format!("{:?}", receipt.classification()));
    }
    P::project(receipt, &mut value);
    if let Some(process) = receipt.process() {
        value["process"] = process_value(process);
    }
    value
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
