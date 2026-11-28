//! Captured completion launch inputs and durable custody of the existing Process owners.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use crate::knowledge_conversation::ConversationCustodyEntry;
use crate::knowledge_question::KnowledgeQuestionLimits;
use graphit_ai::{
    cli_antigravity::Antigravity,
    cli_antigravity_wire::AntigravityEventData,
    cli_claude::Claude,
    cli_claude_wire::ClaudeEventData,
    cli_codex_wire::CodexWireLimits,
    cli_cursor::Cursor,
    cli_cursor_wire::CursorEventData,
    cli_grok::Grok,
    cli_grok_wire::GrokEventData,
    cli_provider::CliCompletionProvider,
    cli_qwen::Qwen,
    cli_qwen_wire::QwenEventData,
    cli_stream::{StreamLimits, StreamProtocol},
    codex_completion::CompletionLimits,
    knowledge_conversation::{ConversationEngine, ConversationError},
};
use graphit_core::file_io::SnapshotContext;
use graphit_core::file_lock::Cancellation;
use graphit_data::knowledge_index::{KnowledgeIndexContentLimits, KnowledgeIndexReadLimits};
use graphit_hub::{NativeBinding, policy::RequestContext};
use graphit_process::{Limits, Request};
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

/// Concurrent CLI runs (and Kimi servers) one Ask service admits.
const CLI_SLOTS: u32 = 2;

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
        let stop = Cancellation::default();
        let opencode = (provider == CliCompletionProvider::OpenCode).then(OpenCodeProcesses::new);
        Ok(Self::Available(Box::new(AskService {
            program,
            provider,
            environment,
            policy: AskLaunchPolicy::capture(),
            stop,
            cli_slots: Arc::new(tokio::sync::Semaphore::new(CLI_SLOTS as usize)),
            kiro_slots: Arc::new(tokio::sync::Semaphore::new(2)),
            kiro_processes: Mutex::new(Vec::new()),
            opencode,
            kimi: Mutex::new(Vec::new()),
            conversations: Mutex::new(Vec::new()),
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
    cli_slots: Arc<tokio::sync::Semaphore>,
    kiro_slots: Arc<tokio::sync::Semaphore>,
    kiro_processes: Mutex<Vec<Arc<crate::knowledge_kiro_process::KiroProcessOwner>>>,
    opencode: Option<OpenCodeProcesses>,
    kimi: Mutex<Vec<KimiEntry>>,
    conversations: Mutex<Vec<Arc<crate::knowledge_conversation::ConversationCustodyEntry>>>,
}
/// A running Kimi server holds one CLI slot until it is reaped.
type KimiEntry = (
    Arc<graphit_ai::cli_kimi::KimiServer>,
    tokio::sync::OwnedSemaphorePermit,
);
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
        let slot = self.cli_slot().map_err(KnowledgeQuestionError::Request)?;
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
            request,
            self.policy.wire.frame_bytes,
        );
        if let Some(custody) = custody {
            custody.retain_kimi(Arc::clone(&owner));
        }
        self.kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((Arc::clone(&owner), slot));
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
        let entries: Vec<_> = self
            .kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|(owner, _)| Arc::clone(owner))
            .collect();
        let mut done = Vec::new();
        let mut pending = false;
        for owner in entries {
            if owner.observe(deadline).await.joined {
                done.push(owner);
            } else {
                pending = true;
            }
        }
        self.kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|(owner, _)| !done.iter().any(|joined| Arc::ptr_eq(owner, joined)));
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
    async fn reap_conversations(&self, deadline: Instant) -> bool {
        let entries = self
            .conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut pending = false;
        for entry in entries {
            if entry.opencode_owner().is_some() && !entry.observe_opencode(deadline).await {
                pending = true;
            }
            if let Some(owner) = entry.kimi_server() {
                let observed = owner.observe(deadline).await;
                if observed.joined {
                    entry.observed_kimi(&observed);
                } else {
                    pending = true;
                }
            }
            if !entry.released() {
                pending = true;
            }
        }
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|entry| !entry.released());
        pending
    }

    /// Admit one CLI run. Fails when the service stopped or every slot is busy.
    pub fn cli_slot(&self) -> io::Result<tokio::sync::OwnedSemaphorePermit> {
        if self.stop.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Arc::clone(&self.cli_slots)
            .try_acquire_owned()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "Knowledge Ask CLI slots busy"))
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
    pub async fn ready(&self, original: &RequestContext<'_>) -> io::Result<()> {
        original.snapshot().required_deadline()?;
        if self.stop.is_cancelled() {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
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
    pub fn stop(&self) {
        self.stop.cancel();
    }
    /// One observation pass over existing owners, without a wait queue or polling.
    pub async fn reap(&self) {
        self.reap_opencode(Instant::now()).await;
        self.reap_kimi(Instant::now()).await;
        self.reap_kiro(Instant::now()).await;
        self.reap_conversations(Instant::now()).await;
    }
    /// Stop new runs, stop owned servers and wait for in-flight CLI runs to finish.
    pub async fn shutdown(&self) -> io::Result<()> {
        self.stop();
        let deadline = Instant::now()
            .checked_add(self.policy.process.cleanup)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        if self.is_opencode() {
            let pending = self.reap_opencode(deadline).await;
            let conversation_pending = self.reap_conversations(deadline).await;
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
            let conversation_pending = self.reap_conversations(deadline).await;
            return if pending || conversation_pending {
                Err(io::ErrorKind::TimedOut.into())
            } else {
                Ok(())
            };
        }
        for (owner, _) in self
            .kimi
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
        {
            owner.stop();
        }
        let mut pending = self.reap_conversations(deadline).await;
        pending |= self.reap_kimi(deadline).await;
        // Every slot returns once in-flight runs have reaped their process trees.
        pending |= tokio::time::timeout_at(deadline.into(), self.cli_slots.acquire_many(CLI_SLOTS))
            .await
            .is_err();
        if pending {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Knowledge Ask processes still running",
            ));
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
    #[cfg(unix)]
    fn codex_fixture_service() -> (AskService, tempfile::TempDir) {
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
        (*service, temp)
    }

    #[test]
    #[cfg(unix)]
    fn cli_slots_admit_two_runs_and_refuse_after_stop() {
        let (service, _temp) = codex_fixture_service();
        let first = service.cli_slot().unwrap();
        let _second = service.cli_slot().unwrap();
        assert_eq!(
            service.cli_slot().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(first);
        let _third = service.cli_slot().unwrap();
        service.stop();
        assert_eq!(
            service.cli_slot().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }

    /// Both CLI slots stay held, so shutdown reports running processes after a short bound.
    #[cfg(unix)]
    pub(crate) fn with_held_cli_slots() -> (
        AskService,
        tempfile::TempDir,
        Vec<tokio::sync::OwnedSemaphorePermit>,
    ) {
        let (mut service, temp) = codex_fixture_service();
        service.policy.process.cleanup = Duration::from_millis(100);
        let held = (0..CLI_SLOTS)
            .map(|_| service.cli_slot().unwrap())
            .collect();
        (service, temp, held)
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn shutdown_waits_for_running_cli_processes() {
        let (service, _temp, held) = with_held_cli_slots();
        let error = service.shutdown().await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        drop(held);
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
        let mut future=Box::pin(run_kiro(&original,transport,service.kiro_engine().unwrap(),custody.configure(|turn| turn.configure_kiro_session(service.program(),temp.path(),&original)).unwrap(),service.kiro_prompt(serde_json::json!({"question":"bounded","pages":[{"slug":"Paris","body":"physical fixture"}]}).to_string(),"fixture-model"),service.kiro_limits(),&mut sink));
        if after_receipt {
            let receipt = future.as_mut().await.unwrap();
            assert!(receipt.response().is_some());
            assert!(!owner.clean_joined().await);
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

/// Launch and conversation binding of one stream-JSON CLI.
pub(crate) trait StreamCli: StreamProtocol + 'static {
    /// Public provider name in progress events and conversation bindings.
    const PROVIDER: &'static str;
    const ENGINE: ConversationEngine;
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
    ) -> bool {
        custody.observe(|turn| turn.observe_engine_session(Self::ENGINE, id, original))
    }
}
fn stream_args(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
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
        custody.configure(|turn| turn.configure_claude_request(request, original))
    }
    fn session<'e>(data: &'e ClaudeEventData<'_>) -> Option<&'e str> {
        match data {
            ClaudeEventData::Init(init) => Some(&init.session_id),
            _ => None,
        }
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
        custody.configure(|turn| turn.configure_qwen_request(request, original))
    }
    fn session<'e>(data: &'e QwenEventData<'_>) -> Option<&'e str> {
        match data {
            QwenEventData::Init(init) => Some(&init.session_id),
            _ => None,
        }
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
        custody.configure(|turn| turn.configure_cursor_request(request, original))
    }
    fn session<'e>(data: &'e CursorEventData<'_>) -> Option<&'e str> {
        match data {
            CursorEventData::Init(init) => Some(&init.session_id),
            _ => None,
        }
    }
}
impl StreamCli for Grok {
    const PROVIDER: &'static str = "grok";
    const ENGINE: ConversationEngine = ConversationEngine::Grok;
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
        custody.configure(|turn| turn.configure_antigravity_request(request, original))
    }
    fn session<'e>(data: &'e AntigravityEventData<'_>) -> Option<&'e str> {
        match data {
            AntigravityEventData::Init(init) => Some(&init.conversation_id),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "knowledge_ask_service/grok_tests.rs"]
#[cfg(unix)]
mod grok_tests;
