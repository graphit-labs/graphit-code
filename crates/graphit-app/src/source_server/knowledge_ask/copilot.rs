//! Native Copilot Ask with the original Knowledge admission and registered Process owner.
use super::*;
use crate::{
    knowledge_ask_service::AskService,
    knowledge_question::{DocumentaryQuestionContent, PreparedDocumentaryQuestion, check_read},
};
use graphit_ai::cli_copilot::{CopilotRequest, CopilotSessionStart, CopilotSink, run_copilot};
use graphit_auth::ProjectReadAdmission;
use std::{io, path::Path, sync::Arc};

pub(super) async fn execute(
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
    let host = match service.host() {
        Ok(host) => host,
        Err(error) => return failure(&format!("Knowledge Ask host: {:?}", error.kind())),
    };
    let mut sink = AuthoritySink {
        original: original.snapshot(),
        admission,
        progress,
    };
    let execution = run_copilot(
        original.snapshot(),
        admission,
        &host,
        CopilotRequest {
            session: CopilotSessionStart::Create,
            command: service.copilot_request(cwd),
            model: input.model.clone(),
            prompt,
        },
        service.copilot_limits(),
        &mut sink,
    )
    .await;
    service.reap().await;
    let answer = match &execution {
        Ok(receipt) => Ok(receipt.eligible_text()),
        Err(error) => Err(format!("{:?}", error.reason())),
    };
    match check_read(original.snapshot(), admission) {
        Ok(()) => answered(answer, &documents),
        Err(_) => denied(),
    }
}
struct AuthoritySink<'a, 'admission, 'sink> {
    original: &'a Arc<SnapshotContext>,
    admission: &'a ProjectReadAdmission<'admission>,
    progress: &'a mut ProgressSink<'sink>,
}
impl CopilotSink for AuthoritySink<'_, '_, '_> {
    fn recheck(&self, original: &SnapshotContext) -> io::Result<()> {
        if !std::ptr::eq(self.original.as_ref(), original) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        check_read(self.original, self.admission)
            .map_err(|_| io::ErrorKind::PermissionDenied.into())
    }
    fn session_bound(&mut self, _: &str, _: bool, original: &SnapshotContext) -> io::Result<()> {
        if !std::ptr::eq(self.original.as_ref(), original) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        check_read(self.original, self.admission)
            .map_err(|_| io::ErrorKind::PermissionDenied.into())
    }
    async fn push<'a>(
        &'a mut self,
        event: &'a RawValue,
        original: &'a SnapshotContext,
    ) -> io::Result<()> {
        if !std::ptr::eq(self.original.as_ref(), original) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        check_read(self.original, self.admission).map_err(|_| io::ErrorKind::PermissionDenied)?;
        self.progress
            .emit(&ProgressEvent(event), original)
            .await
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        check_read(self.original, self.admission)
            .map_err(|_| io::ErrorKind::PermissionDenied.into())
    }
}

struct ProgressEvent<'a>(&'a RawValue);
impl Serialize for ProgressEvent<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("provider", "copilot")?;
        map.serialize_entry("event", self.0)?;
        map.end()
    }
}
