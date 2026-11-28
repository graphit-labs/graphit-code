//! OpenCode one-shot Ask with the actual borrowed admission and retained child owner.
use super::*;
use crate::{
    knowledge_ask_service::AskService,
    knowledge_question::{DocumentaryQuestionContent, PreparedDocumentaryQuestion, check_read},
};
use graphit_ai::{
    cli_opencode::{OpencodePhase, OpencodeSink, run_opencode},
    cli_opencode_wire::OpencodeUpdate,
};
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
    let (transport, owner) = match service
        .start_opencode(original.snapshot(), admission, cwd, None)
        .await
    {
        Ok(started) => started,
        Err(error) => return failure(&error.to_string()),
    };
    let mut sink = AuthoritySink {
        original: original.snapshot(),
        admission,
        progress,
    };
    let execution = run_opencode(
        original.snapshot(),
        transport,
        graphit_ai::cli_opencode::OpencodeRequest {
            session: graphit_ai::cli_opencode::OpencodeSessionStart::Create,
            cwd: cwd.to_owned(),
            model: Some(input.model.clone()),
            agent: None,
            prompt,
        },
        service.opencode_limits(),
        &mut sink,
    )
    .await;
    // Custody was registered before run_opencode's first await; join borrows that same owner.
    let joined = service.join_opencode(&owner).await.unwrap_or(false);
    let clean = owner.clean().await;
    service.reap().await;
    let answer = match &execution {
        Ok(_) if !joined || !clean => Err("process cleanup incomplete".to_owned()),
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
impl OpencodeSink for AuthoritySink<'_, '_, '_> {
    fn recheck(&self, original: &SnapshotContext) -> io::Result<()> {
        if !std::ptr::eq(self.original.as_ref(), original) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        check_read(self.original, self.admission)
            .map_err(|_| io::ErrorKind::PermissionDenied.into())
    }
    fn session_bound(&mut self, _: &str, _: bool, original: &SnapshotContext) -> io::Result<()> {
        self.recheck(original)
    }
    async fn push<'a>(
        &'a mut self,
        phase: OpencodePhase,
        update: &'a OpencodeUpdate,
        original: &'a SnapshotContext,
    ) -> io::Result<()> {
        self.recheck(original)?;
        self.progress
            .emit(&ProgressEvent(phase, update), original)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        self.recheck(original)
    }
}
struct ProgressEvent<'a>(OpencodePhase, &'a OpencodeUpdate);
impl Serialize for ProgressEvent<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(3))?;
        map.serialize_entry("provider", "opencode")?;
        map.serialize_entry("phase", &format!("{:?}", self.0))?;
        match self.1 {
            OpencodeUpdate::Known(event) | OpencodeUpdate::Child(event) => {
                map.serialize_entry("event", event.as_ref())?
            }
            OpencodeUpdate::Unknown(params) => map.serialize_entry("event", params)?,
        }
        map.end()
    }
}
