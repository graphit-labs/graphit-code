//! Captured completion launch inputs and durable custody of the existing Process owners.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use crate::knowledge_conversation::ConversationCustodyEntry;
use crate::knowledge_question::KnowledgeQuestionLimits;
use graphit_ai::{
    cli_antigravity::Antigravity,
    cli_antigravity_wire::AntigravityEventData,
    cli_claude::Claude,
    cli_claude_wire::ClaudeEventData,
    cli_codex::CodexReceipt,
    cli_codex_wire::CodexWireLimits,
    cli_cursor::Cursor,
    cli_cursor_wire::CursorEventData,
    cli_grok::Grok,
    cli_grok_wire::GrokEventData,
    cli_provider::CliCompletionProvider,
    cli_qwen::Qwen,
    cli_qwen_wire::QwenEventData,
    cli_stream::{ObservedInit, StreamLimits, StreamProtocol, StreamReceipt},
    codex_completion::CompletionLimits,
    knowledge_conversation::{ConversationEngine, ConversationError},
};
use graphit_core::file_io::SnapshotContext;
use graphit_core::file_lock::Cancellation;
use graphit_data::knowledge_index::{KnowledgeIndexContentLimits, KnowledgeIndexReadLimits};
use graphit_hub::{NativeBinding, policy::RequestContext};
use graphit_process::{
    Cleanup, HostLimits, HostReadiness, HostReport, HostShutdown, HostShutdownObservation, Limits,
    PendingHost, ProcessHost, RemainingProcess, RepairObservation, Request,
};
#[cfg(all(test, unix))]
use std::time::Duration;
use std::{
    ffi::{OsStr, OsString},
    io,
    num::{NonZeroU32, NonZeroUsize},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::task::JoinHandle;

/// Distribution launch limits, captured once rather than accepted from a tool call.
pub(crate) struct AskLaunchPolicy {
    pub wire: CodexWireLimits,
    pub completion: CompletionLimits,
    pub question: KnowledgeQuestionLimits,
    pub process: Limits,
}

impl AskLaunchPolicy {
    fn capture() -> Self {
        let positive = |value| NonZeroUsize::new(value).expect("positive distribution limit");
        let native_cli = crate::cli_launch_policy::CliLaunchPolicy::capture();
        Self {
            wire: native_cli.wire,
            completion: native_cli.completion,
            question: KnowledgeQuestionLimits {
                read: KnowledgeIndexReadLimits {
                    content: KnowledgeIndexContentLimits {
                        max_identifier_bytes: positive(4096),
                    },
                    batch_rows: NonZeroU32::new(128).expect("positive batch"),
                },
                max_query_bytes: positive(64 * 1024),
                max_selected_pages: positive(4096),
                max_prompt_bytes: positive(1024 * 1024),
            },
            process: native_cli.process,
        }
    }
}

enum HostOwner {
    Live(Arc<ProcessHost>),
    Joining(JoinHandle<HostShutdown>),
    Pending(PendingHost),
    // Empty terminal payloads retain the drained phase after reporting its outcome.
    Joined(Option<HostReport>),
    JoinFailed(Option<tokio::task::JoinError>),
}

struct RetainedProcess {
    process: Arc<tokio::sync::Mutex<RemainingProcess>>,
    _prompt_file: Option<tempfile::TempPath>,
}

/// Capture one provider/program selection without filesystem or environment discovery.
pub(crate) fn captured_cli(
    binding: NativeBinding,
    configured: Option<&str>,
) -> io::Result<(CliCompletionProvider, OsString)> {
    if let Some(program) = configured {
        if program.trim().is_empty() || program.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "configured completion CLI is invalid",
            ));
        }
        let name = Path::new(program)
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "configured completion CLI is invalid",
                )
            })?;
        let provider = CliCompletionProvider::for_executable(name)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        return Ok((provider, OsString::from(program)));
    }
    let provider = match binding {
        NativeBinding::Antigravity => CliCompletionProvider::Antigravity,
        NativeBinding::Claude => CliCompletionProvider::Claude,
        NativeBinding::Codex => CliCompletionProvider::Codex,
        NativeBinding::Cursor => CliCompletionProvider::Cursor,
        NativeBinding::KiroV3 => CliCompletionProvider::KiroV3,
        NativeBinding::OpenCode => CliCompletionProvider::OpenCode,
        NativeBinding::Qwen => CliCompletionProvider::Qwen,
        NativeBinding::Kimi => CliCompletionProvider::Kimi,
    };
    Ok((provider, OsString::from(provider.executable())))
}

/// A missing selected CLI retains its resolver cause without choosing another provider.
pub(crate) enum AskAvailability {
    Available(Box<AskService>),
    Unavailable(which::Error),
}
impl AskAvailability {
    pub fn capture(
        provider: CliCompletionProvider,
        program: &OsStr,
        environment: Vec<(OsString, OsString)>,
        cwd: &Path,
    ) -> io::Result<Self> {
        let paths = environment
            .iter()
            .find(|(name, _)| name == OsStr::new("PATH"))
            .map(|(_, value)| value);
        let program = match which::which_in(program, paths, cwd) {
            Ok(program) => program,
            Err(error) => return Ok(Self::Unavailable(error)),
        };
        let process_host = match provider {
            CliCompletionProvider::Antigravity
            | CliCompletionProvider::Claude
            | CliCompletionProvider::Codex
            | CliCompletionProvider::Copilot
            | CliCompletionProvider::Cursor
            | CliCompletionProvider::Grok
            | CliCompletionProvider::Kimi
            | CliCompletionProvider::Qwen => true,
            CliCompletionProvider::KiroV3 | CliCompletionProvider::OpenCode => false,
        };
        let stop = Cancellation::default();
        let host = if process_host {
            Some(Arc::new(ProcessHost::install(
                &stop,
                HostLimits::new(2, 2)?,
            )?))
        } else {
            None
        };
        let opencode = (provider == CliCompletionProvider::OpenCode).then(OpenCodeProcesses::new);
        Ok(Self::Available(Box::new(AskService {
            program,
            provider,
            environment,
            policy: AskLaunchPolicy::capture(),
            stop,
            host: Mutex::new(host),
            kiro_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            kiro_processes: Mutex::new(Vec::new()),
            opencode,
            shutdown: tokio::sync::Mutex::new(None),
            remaining: Mutex::new(Vec::new()),
            kimi: Mutex::new(Vec::new()),
            conversations: Mutex::new(Vec::new()),
            cleanup_failure: Mutex::new(None),
        })))
    }
    pub fn service(&self) -> Option<&AskService> {
        match self {
            Self::Available(service) => Some(service.as_ref()),
            _ => None,
        }
    }
    pub fn unavailable_message(&self) -> String {
        match self {
            Self::Unavailable(error) => format!(
                "Knowledge Ask native CLI unavailable: {error}; install the configured CLI in the startup PATH and restart the service"
            ),
            Self::Available(_) => "Knowledge Ask service stopped".into(),
        }
    }
}

struct OpenCodeProcesses {
    slots: Arc<tokio::sync::Semaphore>,
    owners: Mutex<Vec<Arc<crate::acp_process::AcpProcessOwner>>>,
}
impl OpenCodeProcesses {
    fn new() -> Self {
        Self {
            slots: Arc::new(tokio::sync::Semaphore::new(2)),
            owners: Mutex::new(Vec::new()),
        }
    }
}

pub(crate) struct AskService {
    program: PathBuf,
    provider: CliCompletionProvider,
    environment: Vec<(OsString, OsString)>,
    pub policy: AskLaunchPolicy,
    stop: Cancellation,
    host: Mutex<Option<Arc<ProcessHost>>>,
    kiro_slots: Arc<tokio::sync::Semaphore>,
    kiro_processes: Mutex<Vec<Arc<crate::knowledge_kiro_process::KiroProcessOwner>>>,
    opencode: Option<OpenCodeProcesses>,
    shutdown: tokio::sync::Mutex<Option<HostOwner>>,
    remaining: Mutex<Vec<RetainedProcess>>,
    kimi: Mutex<Vec<Arc<graphit_ai::cli_kimi::KimiServer>>>,
    conversations: Mutex<Vec<Arc<crate::knowledge_conversation::ConversationCustodyEntry>>>,
    cleanup_failure: Mutex<Option<Cleanup>>,
}
impl AskService {
    pub(crate) fn program(&self) -> &Path {
        &self.program
    }

    pub(crate) fn is_copilot(&self) -> bool {
        self.provider == CliCompletionProvider::Copilot
    }
    pub(crate) fn copilot_limits(&self) -> graphit_ai::cli_copilot::CopilotLimits {
        graphit_ai::cli_copilot::CopilotLimits {
            wire: self.policy.wire,
            input_bytes: self.policy.process.stdin_bytes,
            output_bytes: self.policy.process.stdout_bytes,
            prompt_text_bytes: self.policy.question.max_prompt_bytes.get(),
            response_text_bytes: self.policy.completion.max_response_bytes,
        }
    }
    pub(crate) fn copilot_request(&self, cwd: &Path) -> Request {
        Request {
            program: self.program.clone(),
            args: Vec::new(),
            cwd: cwd.to_owned(),
            environment: self.environment.clone(),
            stdin: None,
            limits: self.policy.process,
        }
    }
    pub(crate) fn retain_copilot(&self, receipt: &mut graphit_ai::cli_copilot::CopilotReceipt) {
        self.retain_process(receipt.process_mut());
    }
    pub(crate) fn is_kimi(&self) -> bool {
        self.provider == CliCompletionProvider::Kimi
    }
    pub(crate) fn kimi_limits(&self) -> graphit_ai::cli_kimi::KimiLimits {
        crate::cli_launch_policy::CliLaunchPolicy {
            wire: self.policy.wire,
            completion: self.policy.completion,
            process: self.policy.process,
        }
        .kimi_limits(
            self.policy.question.max_prompt_bytes.get(),
            self.policy.completion.max_response_bytes,
        )
    }
    pub(crate) async fn start_kimi(
        &self,
        original: &Arc<graphit_core::file_io::SnapshotContext>,
        admission: &graphit_auth::ProjectReadAdmission<'_>,
        cwd: &Path,
        custody: Option<&crate::knowledge_conversation::ConversationCustodyEntry>,
    ) -> Result<
        Arc<graphit_ai::cli_kimi::KimiServer>,
        crate::knowledge_question::KnowledgeQuestionError,
    > {
        use crate::knowledge_question::{KnowledgeQuestionError, check_read};
        check_read(original, admission)?;
        let host = self.host().map_err(KnowledgeQuestionError::Request)?;
        let request = Request {
            program: self.program.clone(),
            args: [
                "web",
                "--no-open",
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--log-level",
                "error",
            ]
            .into_iter()
            .map(OsString::from)
            .collect(),
            cwd: cwd.to_owned(),
            environment: self.environment.clone(),
            stdin: None,
            limits: self.policy.process,
        };
        let owner = graphit_ai::cli_kimi::spawn_kimi_server(
            original,
            &host,
            request,
            self.policy.wire.frame_bytes,
        )
        .await;
        if let Some(custody) = custody {
            custody.retain_kimi(Arc::clone(&owner));
        }
        self.kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(Arc::clone(&owner));
        if self.stop.is_cancelled() {
            owner.stop();
            return Err(KnowledgeQuestionError::Request(
                io::ErrorKind::Interrupted.into(),
            ));
        }
        if let Err(error) = check_read(original, admission) {
            owner.stop();
            return Err(error);
        }
        Ok(owner)
    }
    async fn reap_kimi(&self, deadline: Instant) -> bool {
        let entries = self
            .kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut done = Vec::new();
        let mut pending = false;
        for owner in entries {
            let observed = owner.observe(deadline).await;
            if observed.joined {
                if let Some(cleanup) = observed.cleanup {
                    self.conversation_cleanup(cleanup);
                }
                done.push(owner);
            } else {
                pending = true;
            }
        }
        self.kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|owner| !done.iter().any(|joined| Arc::ptr_eq(owner, joined)));
        pending
    }
    pub(crate) fn is_opencode(&self) -> bool {
        self.provider == CliCompletionProvider::OpenCode
    }
    pub(crate) fn opencode_limits(&self) -> graphit_ai::cli_opencode::OpencodeLimits {
        graphit_ai::cli_opencode::OpencodeLimits {
            prompt_text_bytes: self.policy.question.max_prompt_bytes.get(),
            response_text_bytes: self.policy.completion.max_response_bytes,
            notifications: 65536,
            id_bytes: self.policy.wire.id_bytes,
        }
    }
    pub(crate) async fn start_opencode(
        &self,
        original: &Arc<graphit_core::file_io::SnapshotContext>,
        admission: &graphit_auth::ProjectReadAdmission<'_>,
        cwd: &Path,
        conversation: Option<&crate::knowledge_conversation::ConversationCustodyEntry>,
    ) -> Result<
        (
            crate::acp_process::AcpProcess,
            Arc<crate::acp_process::AcpProcessOwner>,
        ),
        crate::knowledge_question::KnowledgeQuestionError,
    > {
        use crate::knowledge_question::{KnowledgeQuestionError, check_read};
        let custody = self
            .opencode
            .as_ref()
            .ok_or_else(|| KnowledgeQuestionError::Request(io::ErrorKind::InvalidInput.into()))?;
        check_read(original, admission)?;
        let deadline = original
            .required_deadline()
            .map_err(KnowledgeQuestionError::Request)?;
        let permit = tokio::select! {
            result=custody.slots.clone().acquire_owned()=>result.map_err(|error|KnowledgeQuestionError::Request(io::Error::other(error)))?,
            ()=original.cancellation().cancelled()=>return Err(KnowledgeQuestionError::Request(io::ErrorKind::Interrupted.into())),
            ()=self.stop.cancelled()=>return Err(KnowledgeQuestionError::Request(io::ErrorKind::Interrupted.into())),
            ()=tokio::time::sleep_until(deadline.into())=>return Err(KnowledgeQuestionError::Request(io::ErrorKind::TimedOut.into())),
        };
        // Serialize the last stop check, spawn and registration with shutdown's
        // owner snapshot. No await separates these operations, across threads too.
        let mut owners = custody
            .owners
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.stop.is_cancelled() {
            return Err(KnowledgeQuestionError::Request(
                io::ErrorKind::Interrupted.into(),
            ));
        }
        check_read(original, admission)?;
        let (transport, owner) = crate::acp_process::spawn(crate::acp_process::AcpLaunch {
            program: &self.program,
            cwd,
            environment: &self.environment,
            original: Arc::clone(original),
            service_stop: self.stop.clone(),
            limits: self.policy.process,
            wire: self.policy.wire,
            permit,
        })
        .map_err(|failure| {
            if let Some(owner) = failure.owner {
                owners.push(Arc::clone(&owner));
                if let Some(conversation) = conversation {
                    conversation.retain_opencode(owner);
                }
            }
            KnowledgeQuestionError::Request(failure.error)
        })?;
        // Register the actual owner before the next await in the caller.
        owners.push(Arc::clone(&owner));
        if let Some(conversation) = conversation {
            conversation.retain_opencode(Arc::clone(&owner));
        }
        Ok((transport, owner))
    }
    pub(crate) async fn join_opencode(
        &self,
        owner: &crate::acp_process::AcpProcessOwner,
    ) -> io::Result<bool> {
        let deadline = Instant::now()
            .checked_add(self.policy.process.cleanup)
            .ok_or(io::ErrorKind::InvalidInput)?;
        // Let the stable native command finish normally after SDK EOF.
        Ok(owner.observe(deadline).await)
    }
    async fn reap_opencode(&self, deadline: Instant) -> bool {
        let Some(custody) = &self.opencode else {
            return false;
        };
        let entries = custody
            .owners
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut joined = Vec::new();
        let mut pending = false;
        for owner in entries {
            if owner.observe(deadline).await {
                joined.push(owner);
            } else {
                pending = true;
            }
        }
        custody
            .owners
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|owner| !joined.iter().any(|done| Arc::ptr_eq(owner, done)));
        pending
    }
    pub(crate) fn kiro_engine(&self) -> Option<graphit_ai::cli_kiro::KiroEngine> {
        use graphit_ai::cli_kiro::KiroEngine;
        match self.provider {
            CliCompletionProvider::KiroV3 => Some(KiroEngine::V3),
            _ => None,
        }
    }
    pub(crate) fn conversation_engine(
        &self,
    ) -> graphit_ai::knowledge_conversation::ConversationEngine {
        use graphit_ai::knowledge_conversation::ConversationEngine;
        match self.provider {
            CliCompletionProvider::Codex => ConversationEngine::Codex,
            CliCompletionProvider::Claude => ConversationEngine::Claude,
            CliCompletionProvider::Copilot => ConversationEngine::Copilot,
            CliCompletionProvider::OpenCode => ConversationEngine::OpenCode,
            CliCompletionProvider::Qwen => ConversationEngine::Qwen,
            CliCompletionProvider::Cursor => ConversationEngine::Cursor,
            CliCompletionProvider::Grok => ConversationEngine::Grok,
            CliCompletionProvider::Kimi => ConversationEngine::Kimi,
            CliCompletionProvider::Antigravity => ConversationEngine::Antigravity,
            CliCompletionProvider::KiroV3 => ConversationEngine::KiroV3,
        }
    }
    pub(crate) fn kiro_new_session(
        &self,
        cwd: &Path,
        model: &str,
    ) -> graphit_ai::cli_kiro::KiroSessionStart {
        let meta = matches!(
            self.kiro_engine(),
            Some(graphit_ai::cli_kiro::KiroEngine::V3)
        )
        .then(|| {
            serde_json::json!({"kiro":{"modelId":model}})
                .as_object()
                .expect("object metadata")
                .clone()
        });
        graphit_ai::cli_kiro::KiroSessionStart::New(
            agent_client_protocol::schema::v1::NewSessionRequest::new(cwd).meta(meta),
        )
    }
    pub(crate) fn kiro_prompt(
        &self,
        text: String,
        model: &str,
    ) -> graphit_ai::cli_kiro::KiroPrompt {
        use agent_client_protocol::schema::v1::{SessionConfigId, SessionConfigValueId};
        use graphit_ai::cli_kiro::{KiroConfigSelection, KiroEngine, KiroPrompt};
        KiroPrompt {
            text,
            selection: matches!(self.kiro_engine(), Some(KiroEngine::V3)).then(|| {
                KiroConfigSelection {
                    config_id: SessionConfigId::new("model"),
                    value_id: SessionConfigValueId::new(model),
                    meta: None,
                }
            }),
        }
    }
    pub(crate) fn kiro_limits(&self) -> graphit_ai::cli_kiro::KiroLimits {
        graphit_ai::cli_kiro::KiroLimits {
            prompt_text_bytes: self.policy.question.max_prompt_bytes.get(),
            response_text_bytes: self.policy.completion.max_response_bytes,
            notifications: 65536,
            id_bytes: self.policy.wire.id_bytes,
        }
    }
    pub(crate) async fn kiro_process(
        &self,
        cwd: &Path,
        original: &Arc<graphit_core::file_io::SnapshotContext>,
        custody: Option<Arc<crate::knowledge_conversation::ConversationCustodyEntry>>,
        allowed: &(dyn Fn() -> bool + Sync),
    ) -> io::Result<(
        crate::knowledge_kiro_process::KiroProcess,
        Arc<crate::knowledge_kiro_process::KiroProcessOwner>,
    )> {
        use crate::knowledge_kiro_process::{KiroProcess, KiroProcessOwner};
        let deadline = original.required_deadline()?;
        let permit = tokio::select! {
            result = self.kiro_slots.clone().acquire_owned() => result.map_err(io::Error::other)?,
            () = original.cancellation().cancelled() => return Err(io::ErrorKind::Interrupted.into()),
            () = self.stop.cancelled() => return Err(io::ErrorKind::Interrupted.into()),
            () = tokio::time::sleep_until(deadline.into()) => return Err(io::ErrorKind::TimedOut.into()),
        };
        original.check()?;
        if !allowed() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if self.stop.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.kiro_engine().ok_or(io::ErrorKind::InvalidInput)?;
        let args: Vec<OsString> = vec!["acp".into(), "--agent-engine=v3".into()];
        let owner = KiroProcessOwner::new(custody);
        self.kiro_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::clone(&owner));
        Ok((
            KiroProcess {
                program: self.program.clone(),
                args,
                cwd: cwd.to_owned(),
                environment: self.environment.clone(),
                original: Arc::clone(original),
                service_stop: self.stop.clone(),
                limits: self.policy.process,
                frame_bytes: self.policy.wire.frame_bytes,
                permit: Some(permit),
                owner: Arc::clone(&owner),
            },
            owner,
        ))
    }
    pub(crate) async fn join_kiro(
        &self,
        owner: &crate::knowledge_kiro_process::KiroProcessOwner,
    ) -> io::Result<bool> {
        let deadline = Instant::now()
            .checked_add(self.policy.process.cleanup)
            .ok_or(io::ErrorKind::InvalidInput)?;
        owner.stop();
        Ok(owner.observe(deadline).await)
    }
    async fn reap_kiro(&self, deadline: Instant) -> bool {
        let entries = self
            .kiro_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut done = Vec::new();
        let mut pending = false;
        for owner in entries {
            if owner.observe(deadline).await {
                done.push(owner);
            } else {
                pending = true;
            }
        }
        self.kiro_processes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|owner| !done.iter().any(|other| Arc::ptr_eq(owner, other)));
        pending
    }
    pub(crate) fn hold_conversation_turn(
        &self,
        turn: graphit_ai::knowledge_conversation::ConversationTurn,
    ) -> Arc<crate::knowledge_conversation::ConversationCustodyEntry> {
        let entry = Arc::new(crate::knowledge_conversation::ConversationCustodyEntry::new(turn));
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::clone(&entry));
        entry
    }
    fn conversation_cleanup(&self, cleanup: Cleanup) {
        if cleanup != Cleanup::NotSpawned && !cleanup.leader_reaped_without_control_failure() {
            self.cleanup_failure
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert(cleanup);
        }
    }
    async fn reap_conversations(&self, deadline: Instant, host_joined: bool) -> bool {
        let entries = self
            .conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut pending = false;
        for entry in entries {
            if host_joined {
                entry.host_joined();
            }
            if entry.opencode_owner().is_some() && !entry.observe_opencode(deadline).await {
                pending = true;
            }
            if let Some(owner) = entry.kimi_server() {
                let observed = owner.observe(deadline).await;
                if observed.joined {
                    if let Some(cleanup) = observed.cleanup {
                        self.conversation_cleanup(cleanup);
                    }
                    entry.observed_kimi(&observed);
                } else {
                    pending = true;
                }
            }
            if let Some(record) = entry.remaining() {
                let Ok(mut process) = record.try_lock() else {
                    pending = true;
                    continue;
                };
                match process.repair(deadline).await {
                    RepairObservation::Observed { cleanup, .. } => {
                        self.conversation_cleanup(cleanup);
                        entry.observed_terminal();
                    }
                    RepairObservation::Pending { .. } => pending = true,
                }
            } else if !entry.released() {
                pending = true;
            }
        }
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|entry| !entry.released());
        pending
    }

    pub fn host(&self) -> io::Result<Arc<ProcessHost>> {
        if self.stop.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.host
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .cloned()
            .ok_or_else(|| io::ErrorKind::BrokenPipe.into())
    }
    pub(crate) fn is_claude(&self) -> bool {
        self.provider == CliCompletionProvider::Claude
    }
    pub(crate) fn is_cursor(&self) -> bool {
        self.provider == CliCompletionProvider::Cursor
    }
    pub(crate) fn is_grok(&self) -> bool {
        self.provider == CliCompletionProvider::Grok
    }
    pub(crate) fn is_antigravity(&self) -> bool {
        self.provider == CliCompletionProvider::Antigravity
    }
    pub(crate) fn is_qwen(&self) -> bool {
        self.provider == CliCompletionProvider::Qwen
    }
    fn stream_request(&self, cwd: &Path, args: Vec<OsString>, stdin: Option<Vec<u8>>) -> Request {
        Request {
            program: self.program.clone(),
            args,
            cwd: cwd.to_owned(),
            environment: self.environment.clone(),
            stdin: stdin.map(Into::into),
            limits: self.policy.process,
        }
    }
    pub(crate) fn grok_request(&self, cwd: &Path, model: &str, prompt_file: &Path) -> Request {
        let mut args = vec!["--prompt-file".into(), prompt_file.as_os_str().to_owned()];
        args.extend(stream_args(&[
            "--output-format",
            "streaming-json",
            "--model",
            model,
            "--verbatim",
            "--deny",
            "*",
        ]));
        self.stream_request(cwd, args, None)
    }
    pub(crate) fn stream_limits(&self) -> StreamLimits {
        StreamLimits {
            wire: self.policy.wire,
            stdout_bytes: self.policy.process.stdout_bytes,
            stderr_bytes: self.policy.process.stderr_bytes,
            frames: 65536,
            response_bytes: self.policy.completion.max_response_bytes,
        }
    }
    /// Transfer immediately; a prompt file lives as long as its process.
    pub(crate) fn retain_stream<P: StreamProtocol>(
        &self,
        receipt: &mut StreamReceipt<P>,
        prompt_file: Option<tempfile::TempPath>,
    ) {
        self.retain_owned(receipt.process_mut(), prompt_file);
    }
    pub async fn ready(&self, original: &RequestContext<'_>) -> io::Result<()> {
        let deadline = original.snapshot().required_deadline()?;
        if self.kiro_engine().is_some() || self.is_opencode() {
            original.snapshot().check()?;
            return if self.stop.is_cancelled() {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(())
            };
        }
        let host = self.host()?;
        let observed = tokio::select! {
            observed = host.ready(deadline) => observed,
            () = original.cancellation().cancelled() => return Err(io::ErrorKind::Interrupted.into()),
        };
        original.snapshot().check()?;
        match observed {
            HostReadiness::Ready => Ok(()),
            HostReadiness::Pending => Err(io::ErrorKind::TimedOut.into()),
            HostReadiness::Failed(error) => Err(io::Error::other(format!(
                "Knowledge Ask host readiness: {error:?}"
            ))),
            HostReadiness::Sealed => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
    pub fn request(&self, cwd: &Path, model: &str) -> Request {
        Request {
            program: self.program.clone(),
            args: ["exec", "--json", "--model", model, "-"]
                .into_iter()
                .map(OsString::from)
                .collect(),
            cwd: cwd.to_owned(),
            environment: self.environment.clone(),
            stdin: None,
            limits: self.policy.process,
        }
    }
    /// Transfer immediately, before any await can drop the borrowed receipt.
    pub fn retain(&self, receipt: &mut CodexReceipt<'_>) {
        self.retain_process(receipt.process_mut());
    }
    fn retain_process(
        &self,
        process: Option<&mut Result<graphit_process::Outcome, graphit_process::Failure>>,
    ) {
        self.retain_owned(process, None);
    }
    fn retain_owned(
        &self,
        process: Option<&mut Result<graphit_process::Outcome, graphit_process::Failure>>,
        prompt_file: Option<tempfile::TempPath>,
    ) {
        let remaining = match process {
            Some(Ok(process)) => process.remaining.take(),
            Some(Err(process)) => process.remaining.take(),
            None => None,
        };
        if let Some(remaining) = remaining {
            self.remaining
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(RetainedProcess {
                    process: Arc::new(tokio::sync::Mutex::new(remaining)),
                    _prompt_file: prompt_file,
                });
        }
    }
    pub fn stop(&self) {
        self.stop.cancel();
    }
    fn observed(&self, record: &Arc<tokio::sync::Mutex<RemainingProcess>>, cleanup: Cleanup) {
        if !matches!(cleanup, Cleanup::Complete | Cleanup::NotSpawned) {
            self.cleanup_failure
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get_or_insert(cleanup);
        }
        self.remaining
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|retained| !Arc::ptr_eq(&retained.process, record));
    }
    /// One observation pass over existing owners, without a wait queue or polling.
    /// An immediate repair bound observes completed records and preserves pending ones.
    pub async fn reap(&self) {
        self.reap_opencode(Instant::now()).await;
        self.reap_kimi(Instant::now()).await;
        self.reap_kiro(Instant::now()).await;
        self.reap_conversations(Instant::now(), false).await;
        let records = self
            .remaining
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|record| Arc::clone(&record.process))
            .collect::<Vec<_>>();
        for record in records {
            if let Ok(mut process) = record.try_lock()
                && let RepairObservation::Observed { cleanup, .. } =
                    process.repair(Instant::now()).await
            {
                self.observed(&record, cleanup);
            }
        }
    }
    /// Waiters borrow durable owners. Cancelling a waiter never aborts the Host join.
    pub async fn shutdown(&self) -> io::Result<()> {
        self.stop();
        let deadline = Instant::now()
            .checked_add(self.policy.process.cleanup)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        if self.is_opencode() {
            let pending = self.reap_opencode(deadline).await;
            let conversation_pending = self.reap_conversations(deadline, false).await;
            return if pending || conversation_pending {
                Err(io::ErrorKind::TimedOut.into())
            } else {
                Ok(())
            };
        }
        if self.kiro_engine().is_some() {
            let entries = self
                .kiro_processes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            for owner in entries {
                owner.stop();
            }
            let pending = self.reap_kiro(deadline).await;
            let conversation_pending = self.reap_conversations(deadline, false).await;
            return if pending || conversation_pending {
                Err(io::ErrorKind::TimedOut.into())
            } else {
                Ok(())
            };
        }
        let mut owner = self.shutdown.lock().await;
        if owner.is_none()
            && let Some(host) = self
                .host
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
        {
            *owner = Some(HostOwner::Live(host));
        }
        if matches!(owner.as_ref(), Some(HostOwner::Live(_))) {
            let Some(HostOwner::Live(host)) = owner.take() else {
                unreachable!()
            };
            match Arc::try_unwrap(host) {
                Ok(host) => {
                    *owner = Some(HostOwner::Joining(tokio::spawn(host.shutdown(deadline))))
                }
                Err(host) => {
                    *owner = Some(HostOwner::Live(host));
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "Knowledge Ask Host still borrowed by native jobs",
                    ));
                }
            }
        }
        if let Some(HostOwner::Joining(join)) = owner.as_mut() {
            let result = join.await;
            *owner = Some(match result {
                Err(error) => HostOwner::JoinFailed(Some(error)),
                Ok(result) => match result {
                    HostShutdown::Joined(report) => HostOwner::Joined(Some(report)),
                    HostShutdown::Pending(pending) => HostOwner::Pending(pending),
                },
            });
        }
        if let Some(HostOwner::Pending(pending)) = owner.as_mut()
            && let HostShutdownObservation::Joined(report) = pending.repair(deadline).await
        {
            *owner = Some(HostOwner::Joined(Some(report)));
        }
        let records = self
            .remaining
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|record| Arc::clone(&record.process))
            .collect::<Vec<_>>();
        let mut pending = false;
        for record in records {
            let mut process = record.lock().await;
            match process.repair(deadline).await {
                RepairObservation::Pending { .. } => pending = true,
                RepairObservation::Observed { cleanup, .. } => {
                    self.observed(&record, cleanup);
                }
            }
        }
        let joined = matches!(owner.as_ref(), Some(HostOwner::Joined(_)));
        pending |= self.reap_conversations(deadline, joined).await;
        pending |= self.reap_kimi(deadline).await;
        // Keep terminal observations until every awaited repair has returned.
        // Consuming the report preserves the drained phase for the next caller.
        let host = match owner.as_mut() {
            Some(HostOwner::Joined(report)) => match report.take().and_then(|r| r.failure()) {
                Some(error) => Err(io::Error::other(format!(
                    "Knowledge Ask Host join: {error:?}"
                ))),
                None => Ok(()),
            },
            Some(HostOwner::JoinFailed(error)) => match error.take() {
                Some(error) => Err(io::Error::other(error)),
                None => Ok(()),
            },
            _ => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Knowledge Ask Host join pending",
            )),
        };
        host?;
        if pending {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Knowledge Ask Process repair pending",
            ));
        }
        if let Some(cleanup) = self
            .cleanup_failure
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            return Err(io::Error::other(format!(
                "Knowledge Ask Process cleanup: {cleanup:?}"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    include!("knowledge_ask_service_copilot_tests.rs");
    #[test]
    fn cli_capture_separates_hosts_and_keeps_an_explicit_program_path() {
        for host in NativeBinding::ALL {
            let (provider, program) = captured_cli(host, None).unwrap();
            assert_eq!(program, OsStr::new(provider.executable()));
            assert_eq!(provider.as_str(), host.as_str());
        }
        let selected = Path::new("directory with spaces").join("copilot");
        let (provider, program) = captured_cli(NativeBinding::Codex, selected.to_str()).unwrap();
        assert_eq!(provider, CliCompletionProvider::Copilot);
        assert_eq!(program, selected.as_os_str());
        for value in ["", " ", "unknown", "copilot --help", "copilot\0private"] {
            assert_eq!(
                captured_cli(NativeBinding::Codex, Some(value))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn missing_explicit_program_retains_resolver_failure_without_host_fallback() {
        let directory = tempfile::tempdir().unwrap();
        crate::test_agent_fixture::install(
            &directory.path().join("codex"),
            serde_json::json!({"kind":"raw","process":{}}),
        );
        let selected = directory.path().join("missing").join("copilot");
        let available = AskAvailability::capture(
            CliCompletionProvider::Copilot,
            selected.as_os_str(),
            vec![("PATH".into(), directory.path().as_os_str().to_owned())],
            directory.path(),
        )
        .unwrap();
        assert!(matches!(available, AskAvailability::Unavailable(_)));
    }

    #[cfg(unix)]
    use graphit_core::file_io::SnapshotContext;

    #[cfg(unix)]
    fn conversation_fixture(
        original: &Arc<SnapshotContext>,
        program: &Path,
    ) -> (
        tempfile::TempDir,
        graphit_core::artifact_store::PublicationScope,
        graphit_ai::knowledge_conversation::ConversationTurn,
    ) {
        conversation_fixture_engine(
            original,
            program,
            graphit_ai::knowledge_conversation::ConversationEngine::Codex,
        )
    }
    #[cfg(unix)]
    pub(super) fn conversation_fixture_engine(
        original: &Arc<SnapshotContext>,
        program: &Path,
        engine: graphit_ai::knowledge_conversation::ConversationEngine,
    ) -> (
        tempfile::TempDir,
        graphit_core::artifact_store::PublicationScope,
        graphit_ai::knowledge_conversation::ConversationTurn,
    ) {
        use graphit_ai::knowledge_conversation::*;
        use graphit_core::{
            artifact_store::{ArtifactLimits, CopyLimits, PublicationScope, UserIdentity},
            brand::Brand,
            installation_identity::InstallationId,
            project_paths::InstallationPaths,
        };
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let paths = InstallationPaths::resolve(
            Brand::default(),
            temp.path(),
            None,
            Some(&temp.path().join("installation")),
        )
        .unwrap();
        std::fs::create_dir_all(paths.root()).unwrap();
        std::fs::set_permissions(paths.root(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let scope = PublicationScope::user(
            &paths,
            InstallationId::new("app-custody-fixture").unwrap(),
            UserIdentity::new("https://issuer.example".into(), "verified-fixture".into()).unwrap(),
        )
        .unwrap();
        let copy = CopyLimits::new(131072, 128).unwrap();
        let store = KnowledgeConversationStore::new(
            scope.clone(),
            Arc::clone(original),
            ConversationLimits {
                artifacts: ArtifactLimits::new(262144, 4096, copy).unwrap(),

                record_bytes: NonZeroUsize::new(65536).unwrap(),
                field_bytes: NonZeroUsize::new(4096).unwrap(),
                sources: NonZeroUsize::new(128).unwrap(),
                list_records: NonZeroUsize::new(128).unwrap(),
            },
        )
        .unwrap();
        let turn = store
            .begin_create(
                "private-custody",
                ConversationBinding {
                    provider: match engine {
                        ConversationEngine::Codex => "codex",
                        ConversationEngine::Claude => "claude",
                        ConversationEngine::Qwen => "qwen",
                        ConversationEngine::Cursor => "cursor",
                        ConversationEngine::Grok => "grok",
                        ConversationEngine::Kimi => "kimi",
                        ConversationEngine::Antigravity => "antigravity",
                        ConversationEngine::Copilot => "copilot",
                        ConversationEngine::OpenCode => "opencode",
                        ConversationEngine::KiroV3 => "kiro",
                    }
                    .into(),
                    engine,
                    model: "fixture-model".into(),
                    program: program.to_owned(),
                    project_id: "fixture-project".into(),
                    project_version: "fixture-version".into(),
                    sources: Vec::new(),
                },
                original,
            )
            .unwrap();
        (temp, scope, turn)
    }
    #[tokio::test]
    #[cfg(unix)]
    async fn conversation_guard_survives_internal_codex_future_drop_until_actual_host_join() {
        use graphit_ai::{
            cli_codex::{CodexSink, CodexStreamLimits, run_codex},
            cli_codex_wire::CodexEventView,
            codex_completion::{AttemptPurpose, CodexCompletionRun},
        };
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("codex");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({
                "kind":"raw", "process":{
                    "stdout":"{\"type\":\"thread.started\",\"thread_id\":\"private-fixture-id\"}\n",
                    "hold":true
                }
            }),
        );

        let availability = AskAvailability::capture(
            CliCompletionProvider::Codex,
            OsStr::new("codex"),
            vec![("PATH".into(), temp.path().as_os_str().to_owned())],
            temp.path(),
        )
        .unwrap();
        let service = availability.service().unwrap();
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        let (_user, _, turn) = conversation_fixture(&original, service.program());
        let entry = service.hold_conversation_turn(turn);
        let host = service.host().unwrap();
        assert!(matches!(
            host.ready(original.required_deadline().unwrap()).await,
            HostReadiness::Ready
        ));
        let started = tokio::sync::Notify::new();
        struct Observe<'a> {
            started: &'a tokio::sync::Notify,
            entry: Arc<crate::knowledge_conversation::ConversationCustodyEntry>,
            original: &'a Arc<SnapshotContext>,
        }
        impl CodexSink for Observe<'_> {
            async fn push<'a>(
                &'a mut self,
                event: CodexEventView<'a>,
                _: &'a SnapshotContext,
            ) -> Result<(), graphit_process::SinkFailure> {
                if let CodexEventView::ThreadStarted { thread_id } = event {
                    assert!(self.entry.observe(thread_id, self.original));
                    self.started.notify_one();
                }
                Ok(())
            }
        }
        let mut sink = Observe {
            started: &started,
            entry: Arc::clone(&entry),
            original: &original,
        };
        let mut run = CodexCompletionRun::new(
            &original,
            Some("fixture-model"),
            &service.policy.wire,
            service.policy.completion,
        )
        .unwrap();
        let request = service.request(temp.path(), "fixture-model");
        let mut execution = Box::pin(run_codex(
            &mut run,
            &host,
            request,
            AttemptPurpose::Request,
            None,
            CodexStreamLimits {
                stdout_bytes: 65536,
                stderr_bytes: 65536,
            },
            &mut sink,
        ));
        tokio::select! { ()=started.notified()=>(), _=&mut execution=>panic!("transport unexpectedly returned before controlled drop") }
        drop(execution);
        drop(host);
        assert!(entry.remaining().is_none());
        assert!(!entry.released());

        service.reap().await;
        assert!(!entry.released());

        service.shutdown().await.unwrap();
        assert!(entry.released());
        assert!(service.conversations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn busy_host_pre_submit_failure_releases_actual_user_writer_without_receipt_fabrication()
    {
        use graphit_ai::{
            cli_codex::{CodexReason, CodexSink, CodexStreamLimits, run_codex},
            cli_codex_wire::CodexEventView,
            codex_completion::{AttemptPurpose, CodexCompletionRun},
        };
        struct Ignore;
        impl CodexSink for Ignore {
            async fn push<'a>(
                &'a mut self,
                _: CodexEventView<'a>,
                _: &'a SnapshotContext,
            ) -> Result<(), graphit_process::SinkFailure> {
                panic!("pre-submit busy must not emit a native event")
            }
        }

        let stop = Cancellation::default();
        let host = ProcessHost::install(&stop, HostLimits::new(2, 2).unwrap()).unwrap();
        assert!(matches!(
            host.ready(Instant::now() + Duration::from_secs(5)).await,
            HostReadiness::Ready
        ));
        let executable = tempfile::tempdir().unwrap();
        let program = executable.path().join("codex");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({"kind":"raw","process":{}}),
        );
        let service = AskService {
            program,
            provider: CliCompletionProvider::Codex,
            kiro_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            kiro_processes: Mutex::new(Vec::new()),
            opencode: None,
            environment: Vec::new(),
            policy: AskLaunchPolicy::capture(),
            stop,
            host: Mutex::new(Some(Arc::new(host))),
            shutdown: tokio::sync::Mutex::new(None),
            remaining: Mutex::new(Vec::new()),
            kimi: Mutex::new(Vec::new()),
            conversations: Mutex::new(Vec::new()),
            cleanup_failure: Mutex::new(None),
        };
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        let (_user, scope, turn) = conversation_fixture(&original, service.program());
        let entry = service.hold_conversation_turn(turn);
        let host = service.host().unwrap();
        let (first_stop, first) = graphit_process::operation(&original, &host).unwrap();
        let (second_stop, second) = graphit_process::operation(&original, &host).unwrap();

        let mut run = CodexCompletionRun::new(
            &original,
            Some("fixture-model"),
            &service.policy.wire,
            service.policy.completion,
        )
        .unwrap();
        let mut failure = run_codex(
            &mut run,
            &host,
            service.request(scope.user_root().unwrap(), "fixture-model"),
            AttemptPurpose::Request,
            None,
            CodexStreamLimits {
                stdout_bytes: 65536,
                stderr_bytes: 65536,
            },
            &mut Ignore,
        )
        .await
        .expect_err("actual host capacity denial");
        assert!(matches!(failure.reason(), CodexReason::Admission(_)));
        assert!(failure.receipt().process().is_none());
        entry.retain(failure.receipt_mut());
        entry.release_pre_submit_failure(&failure);
        assert!(entry.released());
        assert!(matches!(
            entry.finish(&original, true),
            crate::knowledge_conversation::ConversationPersistence::NotStarted
        ));
        assert!(
            !graphit_core::file_lock::FileLock::is_locked(
                scope.runtime_root().join("artifact-store.lock")
            )
            .unwrap()
        );
        assert!(
            failure.receipt().process().is_none(),
            "do not invent NotSpawned receipt"
        );
        drop(first);
        drop(first_stop);
        drop(second);
        drop(second_stop);
        drop(host);
        service.shutdown().await.unwrap();
    }
    #[tokio::test]
    #[cfg(unix)]
    async fn claude_busy_host_pre_submit_failure_releases_writer_without_receipt_fabrication() {
        use graphit_ai::{
            cli_claude_wire::ClaudeEvent,
            cli_stream::{StreamReason, StreamSink, run_stream},
        };
        struct Ignore;
        impl StreamSink<Claude> for Ignore {
            async fn push<'a, 'e>(
                &'a mut self,
                _: &'a ClaudeEvent<'e>,
                _: &'a SnapshotContext,
            ) -> Result<(), graphit_process::SinkFailure> {
                panic!("pre-submit busy must not emit a native event")
            }
        }

        let stop = Cancellation::default();
        let host = ProcessHost::install(&stop, HostLimits::new(2, 2).unwrap()).unwrap();
        assert!(matches!(
            host.ready(Instant::now() + Duration::from_secs(5)).await,
            HostReadiness::Ready
        ));
        let executable = tempfile::tempdir().unwrap();
        let program = executable.path().join("claude");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({"kind":"raw","process":{}}),
        );
        let service = AskService {
            program,
            provider: CliCompletionProvider::Claude,
            kiro_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            kiro_processes: Mutex::new(Vec::new()),
            opencode: None,
            environment: Vec::new(),
            policy: AskLaunchPolicy::capture(),
            stop,
            host: Mutex::new(Some(Arc::new(host))),
            shutdown: tokio::sync::Mutex::new(None),
            remaining: Mutex::new(Vec::new()),
            kimi: Mutex::new(Vec::new()),
            conversations: Mutex::new(Vec::new()),
            cleanup_failure: Mutex::new(None),
        };
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        let (_user, scope, turn) = conversation_fixture_engine(
            &original,
            service.program(),
            graphit_ai::knowledge_conversation::ConversationEngine::Claude,
        );
        let entry = service.hold_conversation_turn(turn);
        let host = service.host().unwrap();
        let (first_stop, first) = graphit_process::operation(&original, &host).unwrap();
        let (second_stop, second) = graphit_process::operation(&original, &host).unwrap();

        let mut request = <Claude as StreamCli>::request(
            &service,
            scope.user_root().unwrap(),
            "fixture-model",
            "fixture prompt".into(),
        )
        .unwrap()
        .0;
        entry.configure_claude(&mut request, &original).unwrap();
        let mut failure = run_stream::<Claude, _>(
            &original,
            &host,
            request,
            service.stream_limits(),
            &mut Ignore,
        )
        .await
        .expect_err("actual host capacity denial");
        assert!(matches!(failure.reason(), StreamReason::Admission(_)));
        assert!(failure.receipt().process().is_none());
        entry.retain_stream(failure.receipt_mut());
        entry.release_pre_submit_stream_failure(&failure);
        assert!(entry.released());
        assert!(matches!(
            entry.finish(&original, true),
            crate::knowledge_conversation::ConversationPersistence::NotStarted
        ));
        assert!(
            !graphit_core::file_lock::FileLock::is_locked(
                scope.runtime_root().join("artifact-store.lock")
            )
            .unwrap()
        );
        assert!(
            failure.receipt().process().is_none(),
            "do not invent NotSpawned receipt"
        );
        drop(first);
        drop(first_stop);
        drop(second);
        drop(second_stop);
        drop(host);
        service.shutdown().await.unwrap();
    }
    #[tokio::test]
    #[cfg(unix)]
    async fn claude_conversation_guard_survives_future_drop_until_actual_host_join() {
        use graphit_ai::{
            cli_claude_wire::ClaudeEvent,
            cli_stream::{StreamSink, run_stream},
        };
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("claude");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({
                "kind":"raw", "process":{
                    "stdout":"{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"private-fixture-id\",\"model\":\"fixture-model\"}\n",
                    "hold":true
                }
            }),
        );

        let availability = AskAvailability::capture(
            CliCompletionProvider::Claude,
            OsStr::new("claude"),
            vec![("PATH".into(), temp.path().as_os_str().to_owned())],
            temp.path(),
        )
        .unwrap();
        let service = availability.service().unwrap();
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        let (_user, _, turn) = conversation_fixture_engine(
            &original,
            service.program(),
            graphit_ai::knowledge_conversation::ConversationEngine::Claude,
        );
        let entry = service.hold_conversation_turn(turn);
        let host = service.host().unwrap();
        assert!(matches!(
            host.ready(original.required_deadline().unwrap()).await,
            HostReadiness::Ready
        ));
        let started = tokio::sync::Notify::new();
        struct Observe<'a> {
            started: &'a tokio::sync::Notify,
            entry: Arc<crate::knowledge_conversation::ConversationCustodyEntry>,
            original: &'a Arc<SnapshotContext>,
        }
        impl StreamSink<Claude> for Observe<'_> {
            async fn push<'a, 'e>(
                &'a mut self,
                event: &'a ClaudeEvent<'e>,
                _: &'a SnapshotContext,
            ) -> Result<(), graphit_process::SinkFailure> {
                if let ClaudeEventData::Init(init) = &event.data {
                    assert!(self.entry.observe_claude(&init.session_id, self.original));
                    self.started.notify_one();
                }
                Ok(())
            }
        }
        let mut sink = Observe {
            started: &started,
            entry: Arc::clone(&entry),
            original: &original,
        };
        let mut decision =
            crate::knowledge_conversation::ConversationDecisionGuard::new(Arc::clone(&entry));
        let mut request = <Claude as StreamCli>::request(
            &service,
            temp.path(),
            "fixture-model",
            "fixture prompt".into(),
        )
        .unwrap()
        .0;
        entry.configure_claude(&mut request, &original).unwrap();
        decision.submitted();
        let mut execution = Box::pin(run_stream::<Claude, _>(
            &original,
            &host,
            request,
            service.stream_limits(),
            &mut sink,
        ));
        tokio::select! { ()=started.notified()=>(), _=&mut execution=>panic!("transport unexpectedly returned before controlled drop") }
        drop(execution);
        drop(decision);
        drop(host);
        assert!(entry.remaining().is_none());
        assert!(!entry.released());

        service.reap().await;
        assert!(!entry.released());

        service.shutdown().await.unwrap();
        assert!(entry.released());
        assert!(service.conversations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn claude_reap_receipt_releases_writer_only_after_observed_cleanup() {
        use graphit_ai::{
            cli_claude_wire::ClaudeEvent,
            cli_stream::{StreamSink, run_stream},
        };
        use std::os::unix::process::ExitStatusExt;

        const INIT: &str = "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"remaining-fixture-id\",\"model\":\"fixture-model\"}\n";
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("claude");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({
                "kind":"raw", "process":{
                    "stdout":INIT, "ignore_term":true, "hold":true
                }
            }),
        );
        let availability = AskAvailability::capture(
            CliCompletionProvider::Claude,
            OsStr::new("claude"),
            vec![("PATH".into(), temp.path().as_os_str().to_owned())],
            temp.path(),
        )
        .unwrap();
        let service = availability.service().unwrap();
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(10),
            Cancellation::default(),
        ));
        let (_user, scope, turn) = conversation_fixture_engine(
            &original,
            service.program(),
            graphit_ai::knowledge_conversation::ConversationEngine::Claude,
        );
        let entry = service.hold_conversation_turn(turn);
        let mut decision =
            crate::knowledge_conversation::ConversationDecisionGuard::new(Arc::clone(&entry));
        let host = service.host().unwrap();
        assert!(matches!(
            host.ready(original.required_deadline().unwrap()).await,
            HostReadiness::Ready
        ));
        struct ObserveInit<'a> {
            entry: Arc<crate::knowledge_conversation::ConversationCustodyEntry>,
            original: &'a Arc<SnapshotContext>,
            entered: Option<tokio::sync::oneshot::Sender<()>>,
        }
        impl StreamSink<Claude> for ObserveInit<'_> {
            async fn push<'a, 'e>(
                &'a mut self,
                event: &'a ClaudeEvent<'e>,
                _: &'a SnapshotContext,
            ) -> Result<(), graphit_process::SinkFailure> {
                if let ClaudeEventData::Init(init) = &event.data {
                    assert!(self.entry.observe_claude(&init.session_id, self.original));
                    self.entered.take().unwrap().send(()).unwrap();
                }
                Ok(())
            }
        }
        let (entered, started) = tokio::sync::oneshot::channel();
        let mut sink = ObserveInit {
            entry: Arc::clone(&entry),
            original: &original,
            entered: Some(entered),
        };
        let mut request = <Claude as StreamCli>::request(
            &service,
            temp.path(),
            "fixture-model",
            "fixture prompt".into(),
        )
        .unwrap()
        .0;
        entry.configure_claude(&mut request, &original).unwrap();
        decision.submitted();
        let mut execution = Box::pin(run_stream::<Claude, _>(
            &original,
            &host,
            request,
            service.stream_limits(),
            &mut sink,
        ));
        tokio::select! {
            ready = started => ready.expect("the real Claude Init must be observed"),
            result = &mut execution => panic!("held Claude peer returned before cancellation: {result:?}"),
        }

        service.reap().await;

        assert!(!entry.released());
        assert!(!original.cancellation().is_cancelled());
        original.cancellation().cancel();
        let mut failure = execution.await.expect_err("actual cancellation after Init");
        let process = match failure.receipt().process() {
            Some(Err(process)) => process,
            observed => panic!("cancelled native process receipt required: {observed:?}"),
        };
        assert_eq!(process.reason, graphit_process::Reason::Cancelled);
        assert_eq!(process.observed.stdout, INIT.len() as u64);
        assert_eq!(process.delivered.stdout, INIT.len() as u64);
        assert_eq!(process.observed.stderr, 0);
        assert_eq!(process.delivered.stderr, 0);
        let has_remaining = process.remaining.is_some();
        if !has_remaining {
            assert_eq!(process.cleanup, Cleanup::Complete);
            assert_eq!(process.status.unwrap().signal(), Some(nix::libc::SIGKILL));
            assert_eq!(process.pipes.stdout, graphit_process::PipeEnd::Eof);
            assert_eq!(process.pipes.stderr, graphit_process::PipeEnd::Eof);
        }
        entry.retain_stream(failure.receipt_mut());
        assert_eq!(entry.remaining().is_some(), has_remaining);
        assert!(matches!(
            entry.finish(&original, false),
            crate::knowledge_conversation::ConversationPersistence::Denied
        ));
        decision.decided();
        if has_remaining {
            // This branch covers only a residual actually returned by the SDK.
            // Holding its real observation mutex must prevent premature reap,
            // even if the native driver has already finished in the meantime.
            eprintln!("Claude custody: actual Remaining receipt branch exercised");
            let retained = entry.remaining().unwrap();
            let mut process = retained.lock().await;
            service.reap().await;

            assert!(!entry.released());
            assert!(Arc::ptr_eq(&entry.remaining().unwrap(), &retained));
            let observed = process
                .repair(Instant::now() + Duration::from_secs(5))
                .await;
            match observed {
                RepairObservation::Observed {
                    cleanup: Cleanup::Complete,
                    status: Some(status),
                } => assert_eq!(status.signal(), Some(nix::libc::SIGKILL)),
                observed => panic!("actual native cleanup and exit required: {observed:?}"),
            }

            assert!(!entry.released());
            drop(process);
            service.reap().await;
        } else {
            // A terminal receipt is sufficient; it does not qualify Pending.
            eprintln!("Claude custody: terminal receipt without Remaining exercised");
        }
        assert!(entry.released());
        assert!(entry.remaining().is_none());
        assert!(
            !graphit_core::file_lock::FileLock::is_locked(
                scope.runtime_root().join("artifact-store.lock")
            )
            .unwrap()
        );
        drop(host);
        service.reap().await;
        service.shutdown().await.unwrap();
        assert!(service.conversations.lock().unwrap().is_empty());
        assert!(service.cleanup_failure.lock().unwrap().is_none());
        service.shutdown().await.unwrap();
    }

    #[cfg(unix)]
    async fn paused_host_join(
        fail: bool,
    ) -> (AskService, tempfile::TempDir, Arc<tokio::sync::Notify>) {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("codex");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({"kind":"raw","process":{}}),
        );

        let availability = AskAvailability::capture(
            CliCompletionProvider::Codex,
            OsStr::new("codex"),
            vec![("PATH".into(), temp.path().as_os_str().to_owned())],
            temp.path(),
        )
        .unwrap();
        let AskAvailability::Available(service) = availability else {
            panic!("controlled Ask fixture program must resolve");
        };
        let service = *service;
        let host = service.host.lock().unwrap().take().unwrap();
        assert!(matches!(
            host.ready(Instant::now() + Duration::from_secs(5)).await,
            HostReadiness::Ready
        ));
        let host = Arc::try_unwrap(host).unwrap();
        let release = Arc::new(tokio::sync::Notify::new());
        let released = Arc::clone(&release);
        *service.shutdown.lock().await = Some(HostOwner::Joining(tokio::spawn(async move {
            released.notified().await;
            let result = host.shutdown(Instant::now() + Duration::from_secs(5)).await;
            assert!(
                matches!(&result, HostShutdown::Joined(report) if report.failure().is_none()),
                "controlled fixture requires a physically drained Host"
            );
            assert!(!fail, "controlled join failure after actual Host shutdown");
            result
        })));
        (service, temp, release)
    }

    #[cfg(unix)]
    pub(crate) async fn with_terminal_host_join_failure() -> (AskService, tempfile::TempDir) {
        let (service, temp, release) = paused_host_join(true).await;
        release.notify_one();
        (service, temp)
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn cancelled_join_waiter_keeps_actual_host_owner_and_reports_terminal_failure_once() {
        for fail in [false, true] {
            let (service, _temp, release) = paused_host_join(fail).await;
            assert!(
                tokio::time::timeout(Duration::from_millis(20), service.shutdown())
                    .await
                    .is_err()
            );
            assert!(matches!(
                service.shutdown.lock().await.as_ref(),
                Some(HostOwner::Joining(_))
            ));
            release.notify_one();
            let result = service.shutdown().await;
            assert_eq!(result.is_err(), fail);
            if fail {
                let error = result.unwrap_err();
                let join = error
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<tokio::task::JoinError>()
                    .unwrap();
                assert!(join.is_panic());
                assert!(
                    error
                        .to_string()
                        .contains("controlled join failure after actual Host shutdown")
                );
                assert!(matches!(
                    service.shutdown.lock().await.as_ref(),
                    Some(HostOwner::JoinFailed(None))
                ));
            } else {
                assert!(matches!(
                    service.shutdown.lock().await.as_ref(),
                    Some(HostOwner::Joined(None))
                ));
            }
            service.shutdown().await.unwrap();
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn normal_reap_receipt_preserves_cancelled_terminal_cleanup() {
        use std::os::unix::process::ExitStatusExt;

        // A real startup observation precedes cancellation. Normal cleanup may
        // finish completely; no scheduling-dependent residual is required.
        struct Started {
            entered: Option<tokio::sync::oneshot::Sender<()>>,
            stdout: usize,
        }
        impl graphit_process::IncrementalSink for Started {
            async fn push<'a>(
                &'a mut self,
                chunk: graphit_process::Chunk<'a>,
                _: &'a SnapshotContext,
            ) -> Result<(), graphit_process::SinkFailure> {
                if chunk.stream() == graphit_process::Stream::Stdout {
                    self.stdout += chunk.bytes().len();
                    assert!(self.stdout <= b"started\n".len());
                    if self.stdout == b"started\n".len() {
                        self.entered.take().unwrap().send(()).unwrap();
                    }
                }
                Ok(())
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("native-process");
        crate::test_agent_fixture::install(
            &program,
            serde_json::json!({
                "kind":"raw", "process":{"stdout":"started\n","hold":true}
            }),
        );

        let stop = Cancellation::default();
        let host = ProcessHost::install(&stop, HostLimits::new(2, 2).unwrap()).unwrap();
        assert!(matches!(
            host.ready(Instant::now() + Duration::from_secs(5)).await,
            HostReadiness::Ready
        ));
        let service = AskService {
            program,
            provider: CliCompletionProvider::Codex,
            kiro_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            kiro_processes: Mutex::new(Vec::new()),
            opencode: None,
            environment: Vec::new(),
            policy: AskLaunchPolicy::capture(),
            stop,
            host: Mutex::new(Some(Arc::new(host))),
            shutdown: tokio::sync::Mutex::new(None),
            remaining: Mutex::new(Vec::new()),
            kimi: Mutex::new(Vec::new()),
            conversations: Mutex::new(Vec::new()),
            cleanup_failure: Mutex::new(None),
        };
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(10),
            Cancellation::default(),
        ));
        let mut request = service.request(temp.path(), "unused-model");
        request.args.clear();
        let host = service.host().unwrap();
        let (_stop, receiver) = graphit_process::operation(&original, &host).unwrap();
        let (entered, started) = tokio::sync::oneshot::channel();
        let mut sink = Started {
            entered: Some(entered),
            stdout: 0,
        };
        let mut execution = Box::pin(graphit_process::run(
            request,
            graphit_process::Retention::None,
            &mut sink,
            receiver,
        ));
        tokio::select! {
            ready = started => ready.expect("the real child must deliver its startup bytes"),
            result = &mut execution => panic!("held child returned before cancellation: {result:?}"),
        }
        service.reap().await;
        assert!(service.remaining.lock().unwrap().is_empty());
        assert!(!original.cancellation().is_cancelled());
        original.cancellation().cancel();
        let mut result = execution.await;
        let failure = result
            .as_ref()
            .expect_err("the original was actually cancelled");
        assert_eq!(failure.reason, graphit_process::Reason::Cancelled);
        assert_eq!(failure.cleanup, Cleanup::Complete);
        assert_eq!(failure.status.unwrap().signal(), Some(nix::libc::SIGTERM));
        assert_eq!(failure.pipes.stdout, graphit_process::PipeEnd::Eof);
        assert_eq!(failure.pipes.stderr, graphit_process::PipeEnd::Eof);
        assert_eq!(failure.observed.stdout, b"started\n".len() as u64);
        assert_eq!(failure.delivered.stdout, b"started\n".len() as u64);
        assert_eq!(failure.observed.stderr, 0);
        assert_eq!(failure.delivered.stderr, 0);
        assert!(failure.remaining.is_none());
        service.retain_process(Some(&mut result));
        assert!(service.remaining.lock().unwrap().is_empty());
        drop(host);
        service.shutdown().await.unwrap();
        service.reap().await;
        assert!(service.remaining.lock().unwrap().is_empty());
        assert!(service.cleanup_failure.lock().unwrap().is_none());
        service.shutdown().await.unwrap();
    }
    #[tokio::test]
    #[cfg(unix)]
    async fn kiro_internal_future_drop_keeps_user_writer_until_owned_child_join() {
        kiro_drop_stage(false).await;
    }
    #[tokio::test]
    #[cfg(unix)]
    async fn kiro_app_drop_after_receipt_keeps_user_writer_until_owned_child_join() {
        kiro_drop_stage(true).await;
    }
    #[cfg(unix)]
    async fn kiro_drop_stage(after_receipt: bool) {
        use agent_client_protocol::schema::v1::SessionNotification;
        use graphit_ai::cli_kiro::{KiroDeliveryPhase, KiroSink, run_kiro};
        struct Sink {
            notified: Arc<tokio::sync::Notify>,
            hold_notification: bool,
        }
        impl KiroSink for Sink {
            async fn push<'a>(
                &'a mut self,
                _: KiroDeliveryPhase,
                _: &'a SessionNotification,
                original: &'a SnapshotContext,
            ) -> io::Result<()> {
                original.check()?;
                self.notified.notify_one();
                if self.hold_notification {
                    // Drop the caller inside a real streamed notification, before
                    // it can receive the SDK's terminal receipt.
                    std::future::pending::<()>().await;
                }
                Ok(())
            }
        }
        let binary = PathBuf::from(
            std::env::var_os("GRAPHIT_TEST_KIRO_KNOWLEDGE_FIXTURE")
                .expect("cargo xtask cargo test must emit the Kiro SDK fixture target"),
        );
        assert!(binary.is_absolute() && binary.is_file());
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("kiro-cli");
        std::fs::copy(binary, &program).unwrap();
        let journal = temp.path().join("kiro-journal");

        let availability = AskAvailability::capture(
            CliCompletionProvider::KiroV3,
            OsStr::new("kiro-cli"),
            vec![
                ("PATH".into(), temp.path().as_os_str().to_owned()),
                ("KIRO_CAPTURED".into(), "literal-captured".into()),
                ("KIRO_FIXTURE_MODEL".into(), "fixture-model".into()),
                ("KIRO_FIXTURE_MODE".into(), "answer_exit_gate".into()),
                (
                    "KIRO_FIXTURE_JOURNAL".into(),
                    journal.clone().into_os_string(),
                ),
            ],
            temp.path(),
        )
        .unwrap();
        let service = availability.service().unwrap();
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        let (_user, scope, turn) = conversation_fixture_engine(
            &original,
            service.program(),
            graphit_ai::knowledge_conversation::ConversationEngine::KiroV3,
        );
        let custody = service.hold_conversation_turn(turn);
        let mut decision =
            crate::knowledge_conversation::ConversationDecisionGuard::new(Arc::clone(&custody));
        let (transport, owner) = service
            .kiro_process(temp.path(), &original, Some(Arc::clone(&custody)), &|| true)
            .await
            .unwrap();
        decision.submitted();
        let notified = Arc::new(tokio::sync::Notify::new());
        let mut sink = Sink {
            notified: Arc::clone(&notified),
            hold_notification: !after_receipt,
        };
        let mut future=Box::pin(run_kiro(&original,transport,service.kiro_engine().unwrap(),custody.configure_kiro(service.program(),temp.path(),&original).unwrap(),service.kiro_prompt(serde_json::json!({"question":"bounded","pages":[{"slug":"Paris","body":"physical fixture"}]}).to_string(),"fixture-model"),service.kiro_limits(),&mut sink));
        if after_receipt {
            let receipt = future.as_mut().await.unwrap();
            assert!(receipt.response().is_some());
            assert!(
                !owner.public_observation().await["joined"]
                    .as_bool()
                    .unwrap()
            );
        } else {
            tokio::select! {
                ()=notified.notified()=>{},
                result=&mut future=>panic!("native fixture must stream before pending prompt: {result:?}"),
            }
        }
        assert!(owner.spawned());

        drop(future);
        drop(decision);
        // The native process ignores TERM: losing SDK future ownership must not
        // be mistaken for its actual kernel wait or release the USER writer.

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let events = std::fs::read_to_string(&journal).unwrap();
                if events.lines().any(|line| line == "term_received") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the native peer must observe the owner's actual TERM");

        std::fs::write(journal.with_extension("exit"), b"exit").unwrap();
        assert!(service.join_kiro(&owner).await.unwrap());
        assert!(custody.released());
        assert!(
            !graphit_core::file_lock::FileLock::is_locked(
                scope.runtime_root().join("artifact-store.lock")
            )
            .unwrap()
        );
        assert!(
            owner.public_observation().await["joined"]
                .as_bool()
                .unwrap()
        );
        service.shutdown().await.unwrap();
    }
    #[tokio::test]
    #[cfg(unix)]
    async fn kiro_authority_changed_while_two_real_children_hold_slots_prevents_third_spawn() {
        use crate::knowledge_kiro_process::KiroProcessOwner;
        use agent_client_protocol::schema::v1::SessionNotification;
        use graphit_ai::cli_kiro::{KiroDeliveryPhase, KiroSink, run_kiro};
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::mpsc;
        struct Sink(Option<(mpsc::Sender<Arc<KiroProcessOwner>>, Arc<KiroProcessOwner>)>);
        impl KiroSink for Sink {
            async fn push<'a>(
                &'a mut self,
                _: KiroDeliveryPhase,
                _: &'a SessionNotification,
                original: &'a SnapshotContext,
            ) -> io::Result<()> {
                original.check()?;
                if let Some((ready, owner)) = self.0.take() {
                    ready
                        .send(owner)
                        .await
                        .map_err(|_| io::ErrorKind::BrokenPipe)?;
                }
                Ok(())
            }
        }
        let binary = PathBuf::from(
            std::env::var_os("GRAPHIT_TEST_KIRO_KNOWLEDGE_FIXTURE")
                .expect("cargo xtask cargo test must emit the Kiro SDK fixture target"),
        );
        assert!(binary.is_absolute() && binary.is_file());
        let temp = tempfile::tempdir().unwrap();
        std::fs::copy(binary, temp.path().join("kiro-cli")).unwrap();
        let availability = Arc::new(
            AskAvailability::capture(
                CliCompletionProvider::KiroV3,
                OsStr::new("kiro-cli"),
                vec![
                    ("PATH".into(), temp.path().as_os_str().to_owned()),
                    ("KIRO_CAPTURED".into(), "literal-captured".into()),
                    ("KIRO_FIXTURE_MODEL".into(), "fixture-model".into()),
                    ("KIRO_FIXTURE_MODE".into(), "cancel".into()),
                    (
                        "KIRO_FIXTURE_JOURNAL".into(),
                        temp.path().join("journal").into_os_string(),
                    ),
                ],
                temp.path(),
            )
            .unwrap(),
        );
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        let (ready, mut receive) = mpsc::channel(2);
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let availability = Arc::clone(&availability);
            let original = Arc::clone(&original);
            let cwd = temp.path().to_owned();
            let ready = ready.clone();
            tasks.push(tokio::spawn(async move {
                let service = availability.service().unwrap();
                let (transport,owner) = service.kiro_process(&cwd,&original,None,&||true).await.unwrap();
                let mut sink = Sink(Some((ready, Arc::clone(&owner))));
                let _result = run_kiro(&original,transport,service.kiro_engine().unwrap(),service.kiro_new_session(&cwd,"fixture-model"),service.kiro_prompt(serde_json::json!({"question":"bounded","pages":[{"slug":"Paris","body":"physical"}]}).to_string(),"fixture-model"),service.kiro_limits(),&mut sink).await;
                assert!(service.join_kiro(&owner).await.unwrap());
            }));
        }
        drop(ready);
        let owners = tokio::time::timeout_at(original.required_deadline().unwrap().into(), async {
            [receive.recv().await.unwrap(), receive.recv().await.unwrap()]
        })
        .await
        .expect("both native children must stream before the admission check");
        assert!(owners.iter().all(|o| o.spawned()));
        let service = availability.service().unwrap();
        let (_user, scope, turn) = conversation_fixture_engine(
            &original,
            service.program(),
            graphit_ai::knowledge_conversation::ConversationEngine::KiroV3,
        );
        let custody = service.hold_conversation_turn(turn);
        let decision =
            crate::knowledge_conversation::ConversationDecisionGuard::new(Arc::clone(&custody));
        let check = || true;
        let mut waiting = Box::pin(service.kiro_process(
            temp.path(),
            &original,
            Some(Arc::clone(&custody)),
            &check,
        ));
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());

        drop(waiting);
        drop(decision);
        assert!(custody.released());
        assert!(
            !graphit_core::file_lock::FileLock::is_locked(
                scope.runtime_root().join("artifact-store.lock")
            )
            .unwrap()
        );
        assert_eq!(service.kiro_processes.lock().unwrap().len(), 2);
        let allowed = AtomicBool::new(true);
        let check = || allowed.load(Ordering::SeqCst);
        let mut third = Box::pin(service.kiro_process(temp.path(), &original, None, &check));
        assert!(futures_util::poll!(third.as_mut()).is_pending());
        allowed.store(false, Ordering::SeqCst);
        for owner in &owners {
            owner.stop();
        }
        let result = third.await;
        assert_eq!(
            result
                .err()
                .expect("authority must be rechecked after queue wait")
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(temp.path().join("journal"))
                .unwrap()
                .lines()
                .filter(|e| *e == "engine_v3")
                .count(),
            2
        );
        service.shutdown().await.unwrap();
    }
}

/// Launch, conversation binding and receipt projection of one stream-JSON CLI.
pub(crate) trait StreamCli: StreamProtocol + 'static {
    /// Public provider name in receipts, progress events and conversation bindings.
    const PROVIDER: &'static str;
    const ENGINE: ConversationEngine;
    /// Whether receipts report frame classification.
    const CLASSIFIED: bool = true;
    /// Whether events before the native init frame are rejected by conversations.
    const INIT_FIRST: bool = false;
    /// Diagnostic prefix when preparing native input fails.
    const INPUT_ERROR: &'static str = "";
    /// The one-shot request; a returned prompt file must outlive the process.
    fn request(
        service: &AskService,
        cwd: &Path,
        model: &str,
        prompt: String,
    ) -> io::Result<(Request, Option<tempfile::TempPath>)>;
    /// Bind the request to the held conversation turn.
    fn configure(
        custody: &ConversationCustodyEntry,
        request: &mut Request,
        prompt_file: Option<tempfile::TempPath>,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError>;
    /// The native session id an event announces, if any.
    fn session<'e>(data: &'e Self::Data<'_>) -> Option<&'e str>;
    /// Record the announced session on the held turn; false fails the run.
    fn observe_session(
        custody: &ConversationCustodyEntry,
        id: &str,
        original: &Arc<SnapshotContext>,
    ) -> bool;
    /// Provider observations added to every receipt projection.
    fn project(_receipt: &StreamReceipt<Self>, _value: &mut serde_json::Value) {}
    /// Observations added only to one-shot Ask receipts.
    fn project_ask(_receipt: &StreamReceipt<Self>, _value: &mut serde_json::Value) {}
}
fn stream_args(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}
fn project_init(init: Option<&ObservedInit>, value: &mut serde_json::Value) {
    if let Some(init) = init {
        value["observed_init"] =
            serde_json::json!({"session_id":init.session_id,"model":init.model});
    }
}
fn private_prompt(prompt: &str) -> io::Result<tempfile::TempPath> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix("graphit-grok-")
        .tempfile()?;
    file.write_all(prompt.as_bytes())?;
    Ok(file.into_temp_path())
}
impl StreamCli for Claude {
    const PROVIDER: &'static str = "claude";
    const ENGINE: ConversationEngine = ConversationEngine::Claude;
    fn request(
        service: &AskService,
        cwd: &Path,
        model: &str,
        prompt: String,
    ) -> io::Result<(Request, Option<tempfile::TempPath>)> {
        let args = stream_args(&[
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--model",
            model,
        ]);
        Ok((
            service.stream_request(cwd, args, Some(prompt.into_bytes())),
            None,
        ))
    }
    fn configure(
        custody: &ConversationCustodyEntry,
        request: &mut Request,
        _: Option<tempfile::TempPath>,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError> {
        custody.configure_claude(request, original)
    }
    fn observe_session(
        custody: &ConversationCustodyEntry,
        id: &str,
        original: &Arc<SnapshotContext>,
    ) -> bool {
        custody.observe_claude(id, original)
    }
    fn session<'e>(data: &'e ClaudeEventData<'_>) -> Option<&'e str> {
        match data {
            ClaudeEventData::Init(init) => Some(&init.session_id),
            _ => None,
        }
    }
    fn project(receipt: &StreamReceipt<Self>, value: &mut serde_json::Value) {
        project_init(receipt.observed_init(), value);
    }
}
impl StreamCli for Qwen {
    const PROVIDER: &'static str = "qwen";
    const ENGINE: ConversationEngine = ConversationEngine::Qwen;
    fn request(
        service: &AskService,
        cwd: &Path,
        model: &str,
        prompt: String,
    ) -> io::Result<(Request, Option<tempfile::TempPath>)> {
        let args = stream_args(&[
            "--input-format",
            "text",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--model",
            model,
        ]);
        Ok((
            service.stream_request(cwd, args, Some(prompt.into_bytes())),
            None,
        ))
    }
    fn configure(
        custody: &ConversationCustodyEntry,
        request: &mut Request,
        _: Option<tempfile::TempPath>,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError> {
        custody.configure_qwen(request, original)
    }
    fn observe_session(
        custody: &ConversationCustodyEntry,
        id: &str,
        original: &Arc<SnapshotContext>,
    ) -> bool {
        custody.observe_qwen(id, original)
    }
    fn session<'e>(data: &'e QwenEventData<'_>) -> Option<&'e str> {
        match data {
            QwenEventData::Init(init) => Some(&init.session_id),
            _ => None,
        }
    }
    fn project(receipt: &StreamReceipt<Self>, value: &mut serde_json::Value) {
        project_init(receipt.observed_init(), value);
    }
}
impl StreamCli for Cursor {
    const PROVIDER: &'static str = "cursor";
    const ENGINE: ConversationEngine = ConversationEngine::Cursor;
    fn request(
        service: &AskService,
        cwd: &Path,
        model: &str,
        prompt: String,
    ) -> io::Result<(Request, Option<tempfile::TempPath>)> {
        let mut args = stream_args(&[
            "--print",
            "--output-format",
            "stream-json",
            "--model",
            model,
            "--mode",
            "ask",
        ]);
        args.push(prompt.into());
        Ok((service.stream_request(cwd, args, None), None))
    }
    fn configure(
        custody: &ConversationCustodyEntry,
        request: &mut Request,
        _: Option<tempfile::TempPath>,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError> {
        custody.configure_cursor(request, original)
    }
    fn observe_session(
        custody: &ConversationCustodyEntry,
        id: &str,
        original: &Arc<SnapshotContext>,
    ) -> bool {
        custody.observe_cursor(id, original)
    }
    fn session<'e>(data: &'e CursorEventData<'_>) -> Option<&'e str> {
        match data {
            CursorEventData::Init(init) => Some(&init.session_id),
            _ => None,
        }
    }
    fn project(receipt: &StreamReceipt<Self>, value: &mut serde_json::Value) {
        project_init(receipt.observed_init(), value);
    }
    fn project_ask(receipt: &StreamReceipt<Self>, value: &mut serde_json::Value) {
        if let Some(result) = receipt.observed_result() {
            value["observed_result"] = serde_json::json!({"duration_ms":result.duration_ms,
                "duration_api_ms":result.duration_api_ms, "request_id":result.request_id});
        }
    }
}
impl StreamCli for Grok {
    const PROVIDER: &'static str = "grok";
    const ENGINE: ConversationEngine = ConversationEngine::Grok;
    const CLASSIFIED: bool = false;
    const INPUT_ERROR: &'static str = "Grok prompt input";
    fn request(
        service: &AskService,
        cwd: &Path,
        model: &str,
        prompt: String,
    ) -> io::Result<(Request, Option<tempfile::TempPath>)> {
        let file = private_prompt(&prompt)?;
        drop(prompt);
        Ok((service.grok_request(cwd, model, &file), Some(file)))
    }
    fn configure(
        custody: &ConversationCustodyEntry,
        request: &mut Request,
        prompt_file: Option<tempfile::TempPath>,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError> {
        custody.configure_grok(request, prompt_file.expect("Grok prompt file"), original)
    }
    fn observe_session(
        custody: &ConversationCustodyEntry,
        id: &str,
        original: &Arc<SnapshotContext>,
    ) -> bool {
        custody.observe_grok(id, original)
    }
    fn session<'e>(data: &'e GrokEventData<'_>) -> Option<&'e str> {
        match data {
            GrokEventData::End(end) => Some(&end.session_id),
            _ => None,
        }
    }
}
impl StreamCli for Antigravity {
    const PROVIDER: &'static str = "antigravity";
    const ENGINE: ConversationEngine = ConversationEngine::Antigravity;
    const CLASSIFIED: bool = false;
    const INIT_FIRST: bool = true;
    const INPUT_ERROR: &'static str = "Antigravity input";
    fn request(
        service: &AskService,
        cwd: &Path,
        model: &str,
        prompt: String,
    ) -> io::Result<(Request, Option<tempfile::TempPath>)> {
        let input = graphit_ai::cli_antigravity_wire::encode_antigravity_prompt(&prompt)
            .map_err(io::Error::other)?;
        let args = stream_args(&[
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--model",
            model,
        ]);
        Ok((service.stream_request(cwd, args, Some(input)), None))
    }
    fn configure(
        custody: &ConversationCustodyEntry,
        request: &mut Request,
        _: Option<tempfile::TempPath>,
        original: &Arc<SnapshotContext>,
    ) -> Result<(), ConversationError> {
        custody.configure_antigravity(request, original)
    }
    fn observe_session(
        custody: &ConversationCustodyEntry,
        id: &str,
        original: &Arc<SnapshotContext>,
    ) -> bool {
        custody.observe_antigravity(id, original)
    }
    fn session<'e>(data: &'e AntigravityEventData<'_>) -> Option<&'e str> {
        match data {
            AntigravityEventData::Init(init) => Some(&init.conversation_id),
            _ => None,
        }
    }
    fn project(receipt: &StreamReceipt<Self>, value: &mut serde_json::Value) {
        if let Some(init) = receipt.observed_init() {
            value["observed_init"] =
                serde_json::json!({"session_id":init.session_id,"model":init.model});
        }
    }
}

#[cfg(test)]
#[path = "knowledge_ask_service/grok_tests.rs"]
#[cfg(unix)]
mod grok_tests;
