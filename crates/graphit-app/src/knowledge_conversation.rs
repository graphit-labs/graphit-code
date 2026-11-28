//! Configured Incoming MCP access and service-owned native conversation turns.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use graphit_ai::{
    cli_codex::CodexReceipt,
    cli_stream::{StreamFailure, StreamProtocol, StreamReason, StreamReceipt},
    knowledge_conversation::{
        ConversationError, ConversationLimits, ConversationTurn, PublicConversation,
    },
};
use graphit_auth::broker::{BrokerVerifier, project_access::BrokerProjectAccess};
use graphit_core::file_io::SnapshotContext;
use graphit_process::Request;
use std::sync::{Arc, Mutex};

/// Startup configuration selects existing clients; it does not authenticate a request.
pub struct ConversationAccess {
    pub providers: Vec<(String, Arc<BrokerVerifier>)>,
    pub backend: Arc<BrokerProjectAccess>,
    pub limits: ConversationLimits,
}
struct Custody {
    opencode: Option<Arc<crate::acp_process::AcpProcessOwner>>,
    kimi: Option<Arc<graphit_ai::cli_kimi::KimiServer>>,
    prompt_file: Option<tempfile::TempPath>,
    turn: Option<ConversationTurn>,
    terminal: bool,
    persistence_decided: bool,
    failure: Option<ConversationError>,
}
/// Service custody precedes polling the transport.
pub(crate) struct ConversationCustodyEntry(Mutex<Custody>);
impl ConversationCustodyEntry {
    pub(crate) fn new(turn: ConversationTurn) -> Self {
        Self(Mutex::new(Custody {
            opencode: None,
            kimi: None,
            prompt_file: None,
            turn: Some(turn),
            terminal: false,
            persistence_decided: false,
            failure: None,
        }))
    }
    /// Build the native request or session selection through the held turn.
    pub(crate) fn configure<T>(
        &self,
        configure: impl FnOnce(&ConversationTurn) -> Result<T, ConversationError>,
    ) -> Result<T, ConversationError> {
        configure(
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .turn
                .as_ref()
                .expect("held turn"),
        )
    }
    /// Record a native session observation on the held turn; false fails the run.
    pub(crate) fn observe(
        &self,
        observe: impl FnOnce(&mut ConversationTurn) -> Result<(), ConversationError>,
    ) -> bool {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if state.failure.is_some() {
            return false;
        }
        if let Err(error) = observe(state.turn.as_mut().expect("held turn")) {
            state.failure = Some(error);
            return false;
        }
        true
    }
    pub(crate) fn retain_opencode(&self, owner: Arc<crate::acp_process::AcpProcessOwner>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(state.opencode.is_none());
        if state.persistence_decided {
            owner.stop();
        }
        state.opencode = Some(owner);
    }
    pub(crate) fn opencode_owner(&self) -> Option<Arc<crate::acp_process::AcpProcessOwner>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .opencode
            .clone()
    }
    /// The existing ACP owner joins only after its SDK input returned, native pipes
    /// closed and the retained native process tree actually retired.
    pub(crate) async fn observe_opencode(&self, deadline: std::time::Instant) -> bool {
        let owner = {
            let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            match &state.opencode {
                Some(owner) => Arc::clone(owner),
                None => return state.terminal,
            }
        };
        if !owner.observe(deadline).await {
            return false;
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(current) = &state.opencode {
            assert!(Arc::ptr_eq(current, &owner));
        }
        state.terminal = true;
        state.opencode = None;
        if state.persistence_decided {
            state.turn = None;
        }
        true
    }
    /// Refer to the registered native owner before the next await, including
    /// startup failures. This does not create a second Process owner.
    pub(crate) fn retain_kimi(&self, owner: Arc<graphit_ai::cli_kimi::KimiServer>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(state.kimi.is_none());
        if state.persistence_decided {
            owner.stop();
        }
        state.kimi = Some(owner);
    }
    pub(crate) fn kimi_server(&self) -> Option<Arc<graphit_ai::cli_kimi::KimiServer>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .kimi
            .clone()
    }
    /// Only the actual native observation can release this owner reference.
    pub(crate) fn observed_kimi(&self, observation: &graphit_ai::cli_kimi::KimiServerObservation) {
        if !observation.joined {
            return;
        }
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.terminal = true;
        state.kimi = None;
        if state.persistence_decided {
            state.turn = None;
        }
    }
    /// A returned CLI run has reaped its process; mark the turn terminal.
    pub(crate) fn retain_copilot(&self, _: &mut graphit_ai::cli_copilot::CopilotReceipt) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).terminal = true;
    }
    pub(crate) fn configure_grok(
        &self,
        request: &mut Request,
        prompt_file: tempfile::TempPath,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state
            .turn
            .as_ref()
            .expect("held turn")
            .configure_grok_request(request, prompt_file.as_ref(), original)?;
        assert!(state.prompt_file.is_none());
        state.prompt_file = Some(prompt_file);
        Ok(())
    }
    /// A returned run has reaped its process; mark the turn terminal before persistence.
    pub(crate) fn retain_stream<P: StreamProtocol>(&self, receipt: &mut StreamReceipt<P>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if receipt.process().is_some() {
            state.terminal = true;
            state.prompt_file = None;
        }
    }
    pub(crate) fn release_pre_submit_stream_failure<P: StreamProtocol>(
        &self,
        failure: &StreamFailure<P>,
    ) {
        if failure.receipt().process().is_none()
            && matches!(
                failure.reason(),
                StreamReason::Context(_) | StreamReason::Policy
            )
        {
            self.release_unsubmitted();
        }
    }
    /// Called synchronously on the actual receipt, before persistence or any await.
    pub(crate) fn retain(&self, receipt: &mut CodexReceipt<'_>) {
        if receipt.process().is_some() {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).terminal = true;
        }
    }
    /// In the current Codex producer these reasons with no Process return before run.
    pub(crate) fn release_pre_submit_failure(
        &self,
        failure: &graphit_ai::cli_codex::CodexFailure<'_>,
    ) {
        use graphit_ai::cli_codex::CodexReason;
        if failure.receipt().process().is_none()
            && matches!(
                failure.reason(),
                CodexReason::Context(_) | CodexReason::Policy | CodexReason::State
            )
        {
            self.release_unsubmitted();
        }
    }
    /// The caller proves the transport was never polled/submitted in this branch.
    pub(crate) fn release_unsubmitted(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(state.opencode.is_none() && state.kimi.is_none());
        state.prompt_file = None;
        state.persistence_decided = true;
        state.turn = None;
    }
    pub(crate) fn observed_terminal(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.terminal = true;
        state.prompt_file = None;
        if state.persistence_decided {
            state.turn = None;
        }
    }
    /// An internally dropped native future cannot decide to publish later. A dropped
    /// CLI run killed its tree; ACP and Kimi owners keep the writer until they join.
    pub(crate) fn abandon_native(&self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(owner) = &state.opencode {
            owner.stop();
        }
        if let Some(owner) = &state.kimi {
            owner.stop();
        }
        if state.opencode.is_none() && state.kimi.is_none() {
            state.terminal = true;
            state.prompt_file = None;
        }
        state.persistence_decided = true;
        if state.terminal {
            state.turn = None;
        }
    }
    pub(crate) fn finish(
        &self,
        original: &Arc<SnapshotContext>,
        allowed: bool,
    ) -> ConversationPersistence {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.persistence_decided = true;
        let result = if let Some(error) = state.failure.take() {
            ConversationPersistence::Failed(error)
        } else if state.turn.is_none() && !state.terminal {
            ConversationPersistence::NotStarted
        } else if !allowed || state.turn.is_none() {
            ConversationPersistence::Denied
        } else if !state.terminal {
            ConversationPersistence::Pending
        } else {
            match state.turn.as_mut().expect("held turn").commit(original) {
                Ok(record) => ConversationPersistence::Persisted(record),
                Err(error) => ConversationPersistence::Failed(error),
            }
        };
        if state.terminal {
            state.turn = None;
        }
        result
    }
    pub(crate) fn finish_delete(
        &self,
        original: &Arc<SnapshotContext>,
        allowed: bool,
    ) -> ConversationDeletion {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.persistence_decided = true;
        let result = if let Some(error) = state.failure.take() {
            ConversationDeletion::Failed(error)
        } else if state.turn.is_none() && !state.terminal {
            ConversationDeletion::NotStarted
        } else if !allowed || state.turn.is_none() {
            ConversationDeletion::Denied
        } else if !state.terminal {
            ConversationDeletion::Pending
        } else {
            match state
                .turn
                .as_mut()
                .expect("held turn")
                .delete_kiro_record(original)
            {
                Ok(()) => ConversationDeletion::Deleted,
                Err(error) => ConversationDeletion::Failed(error),
            }
        };
        if state.terminal {
            state.turn = None;
        }
        result
    }
    pub(crate) fn released(&self) -> bool {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.turn.is_none()
            && state.kimi.is_none()
            && state.prompt_file.is_none()
            && state.opencode.is_none()
    }
}
pub(crate) enum ConversationPersistence {
    Persisted(PublicConversation),
    Failed(ConversationError),
    Pending,
    NotStarted,
    Denied,
}
pub(crate) enum ConversationDeletion {
    Deleted,
    Failed(ConversationError),
    Pending,
    NotStarted,
    Denied,
}

/// Retains the publication decision across every await in a native conversation caller.
pub(crate) struct ConversationDecisionGuard {
    custody: Option<Arc<ConversationCustodyEntry>>,
    submitted: bool,
}
impl ConversationDecisionGuard {
    pub(crate) fn new(custody: Arc<ConversationCustodyEntry>) -> Self {
        Self {
            custody: Some(custody),
            submitted: false,
        }
    }
    /// Called synchronously after the owned transport is returned, before its first poll.
    pub(crate) fn submitted(&mut self) {
        self.submitted = true;
    }
    pub(crate) fn decided(&mut self) {
        self.custody = None;
    }
}
impl Drop for ConversationDecisionGuard {
    fn drop(&mut self) {
        if let Some(custody) = &self.custody {
            if self.submitted {
                custody.abandon_native();
            } else {
                custody.release_unsubmitted();
            }
        }
    }
}
