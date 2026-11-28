//! Native Kimi Ask with the original Knowledge admission and registered Process owner.
use super::*;
use crate::{
    knowledge_ask_service::AskService,
    knowledge_question::{DocumentaryQuestionContent, PreparedDocumentaryQuestion, check_read},
};
use graphit_ai::cli_kimi::{KimiRequest, KimiSink, run_kimi};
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
    let owner = match service
        .start_kimi(original.snapshot(), admission, cwd, None)
        .await
    {
        Ok(owner) => owner,
        Err(error) => return failure(&error.to_string()),
    };
    let mut sink = AuthoritySink {
        original: original.snapshot(),
        admission,
        progress,
    };
    let endpoint = owner.ready(original.snapshot()).await;
    let (execution, startup_error) = match endpoint {
        Ok(endpoint) => (
            Some(
                run_kimi(
                    original.snapshot(),
                    admission,
                    &endpoint,
                    KimiRequest {
                        session: graphit_ai::cli_kimi::KimiSessionStart::Create,
                        cwd: cwd.to_owned(),
                        model: Some(input.model.clone()),
                        prompt,
                    },
                    service.kimi_limits(),
                    &mut sink,
                )
                .await,
            ),
            None,
        ),
        Err(reason) => (None, Some(format!("{reason:?}"))),
    };
    let error = match &execution {
        Some(Ok(_)) => None,
        Some(Err(error)) => Some(format!("{:?}", error.reason())),
        None => startup_error,
    };
    if error.is_some() {
        owner.stop();
    }
    let cleanup_deadline = Instant::now()
        .checked_add(service.policy.process.cleanup)
        .unwrap_or_else(Instant::now);
    let observed = owner.observe(cleanup_deadline).await;
    service.reap().await;
    let answer = match (error, &execution) {
        (Some(error), _) => Err(error),
        (None, _) if !observed.joined || !observed.clean => {
            Err("process cleanup incomplete".to_owned())
        }
        (None, Some(Ok(receipt))) => Ok(receipt.eligible_text()),
        (None, _) => Ok(None),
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
impl KimiSink for AuthoritySink<'_, '_, '_> {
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

pub(in crate::source_server) struct ProgressEvent<'a>(pub(in crate::source_server) &'a RawValue);
impl Serialize for ProgressEvent<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("provider", "kimi")?;
        map.serialize_entry("event", self.0)?;
        map.end()
    }
}
