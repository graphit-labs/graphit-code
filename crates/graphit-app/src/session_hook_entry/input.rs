//! Decode the host payload: the project directory, the real host and the session.
use super::{Arguments, dedupe::Claim};
use graphit_hub::{
    agents::{Dedupe, HookEvent, NativeBinding},
    policy::RequestContext,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Component, Path, PathBuf},
};
use tokio::io::{AsyncRead, AsyncReadExt};

/// What the payload says about the host session.
#[derive(Clone, Debug, Default)]
pub struct HostInput {
    /// The detected host cannot deliver this event's output: run nothing.
    pub skip: bool,
    /// Claimed before the context is fetched, without its project.
    claim: Option<Claim>,
    /// Session key for hosts that inject only changed content, without its project.
    content: Option<String>,
    /// The project the claims belong to: the resolved project root once it is known.
    project: String,
}
impl HostInput {
    /// The claim taken before the context is fetched, in its project.
    pub fn claim(&self) -> Option<Claim> {
        self.claim.as_ref().map(|claim| Claim {
            key: format!("{}|{}", self.project, claim.key),
            window: claim.window,
        })
    }
    /// The claim for content-deduplicated hosts, keyed by the encoded payload.
    pub fn content_claim(&self, payload: &str) -> Option<Claim> {
        let session = self.content.as_ref()?;
        let digest = hex::encode(Sha256::digest(payload.as_bytes()));
        Some(Claim::new(
            Dedupe::Content,
            format!("{}|{session}|{digest}", self.project),
        ))
    }
    /// Claims follow the resolved project root, which a project's hook and a global install's
    /// hook of the same agent share, so they inject once between them, while a session that
    /// moves to another project gets that project's context.
    pub fn scope(&mut self, project: &Path) {
        self.project = project.display().to_string();
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Native hook input invalid")
}
fn valid_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
}
fn text<'v>(payload: &'v Value, keys: &[&str]) -> Option<&'v str> {
    keys.iter().find_map(|key| payload.get(*key)?.as_str())
}

/// The agent actually running the hook. Copilot, Cursor, Devin, Droid, Grok and others run
/// Claude Code's `.claude/settings.json` hooks; their payloads and process trees tell them
/// apart. The configured agent is the fallback.
pub fn detect(configured: NativeBinding, payload: &Value, ancestors: &[String]) -> NativeBinding {
    let has = |key: &str| payload.get(key).is_some();
    if std::env::var_os("DEVIN_PROJECT_DIR").is_some() {
        return NativeBinding::Devin;
    }
    if has("hookEventName") {
        return NativeBinding::Grok;
    }
    if has("conversationId") || has("workspacePaths") {
        return NativeBinding::Antigravity;
    }
    if has("generation_id") {
        return NativeBinding::Cursor;
    }
    if has("sessionId") && has("timestamp") {
        return NativeBinding::Copilot;
    }
    ancestors
        .iter()
        .find_map(|name| NativeBinding::for_executable(name))
        .unwrap_or(configured)
}

/// Executable basenames of up to four parent processes, nearest first.
/// Unit tests see none: cargo runs under whichever agent launched it, and that tree must not
/// decide the host a test payload asserts.
fn ancestors() -> Vec<String> {
    #[cfg(all(target_os = "linux", not(test)))]
    {
        let mut names = Vec::new();
        let mut pid = std::os::unix::process::parent_id();
        for _ in 0..4 {
            if pid <= 1 {
                break;
            }
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            // Node-based CLIs run as `node /path/to/<agent>`: look at the first two words.
            for word in cmdline.split(|b| *b == 0).take(2) {
                if let Some(name) = Path::new(&*String::from_utf8_lossy(word)).file_name() {
                    names.push(name.to_string_lossy().trim_end_matches(".js").to_owned());
                }
            }
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
            pid = status
                .lines()
                .find_map(|line| line.strip_prefix("PPid:"))
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(0);
        }
        names
    }
    #[cfg(any(not(target_os = "linux"), test))]
    Vec::new()
}

/// Select the project and the real host from one hook payload.
pub(super) fn decode(arguments: &mut Arguments, bytes: &[u8]) -> io::Result<()> {
    decode_with(arguments, bytes, &ancestors())
}

pub(super) fn decode_with(
    arguments: &mut Arguments,
    bytes: &[u8],
    ancestors: &[String],
) -> io::Result<()> {
    arguments
        .event
        .native_name(arguments.engine)
        .map_err(|_| invalid())?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        // An explicit invocation remains usable with closed stdin.
        return Ok(());
    }
    let payload: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if !payload.is_object() {
        return Err(invalid());
    }
    let host = detect(arguments.engine, &payload, ancestors);
    let event: HookEvent = arguments.event;
    let Ok(hook) = event.binding(host) else {
        // The real host has no such event (Copilot drops per-prompt output, for example).
        arguments.host.skip = true;
        return Ok(());
    };
    arguments.engine = host;
    let cwd = text(&payload, &["cwd", "project_path"]).map(PathBuf::from);
    let roots: Vec<PathBuf> = ["workspace_roots", "workspaceRoots", "workspacePaths"]
        .iter()
        .find_map(|key| payload.get(*key)?.as_array())
        .map(|roots| {
            roots
                .iter()
                .filter_map(|root| root.as_str().map(PathBuf::from))
                .collect()
        })
        .unwrap_or_default();
    if cwd.as_deref().is_some_and(|path| !valid_path(path))
        || roots.iter().any(|path| !valid_path(path))
    {
        return Err(invalid());
    }
    if let Some(selected) = &arguments.project_dir {
        if !valid_path(selected)
            || cwd
                .as_deref()
                .is_some_and(|path| !path.starts_with(selected))
            || (!roots.is_empty() && !roots.iter().any(|path| path == selected))
        {
            return Err(invalid());
        }
    } else {
        arguments.project_dir = match (cwd, roots.as_slice()) {
            (Some(cwd), _) => Some(cwd),
            (None, [root]) => Some(root.clone()),
            (None, []) => None,
            _ => return Err(invalid()),
        };
    }
    let session = text(
        &payload,
        &[
            "session_id",
            "sessionId",
            "conversation_id",
            "conversationId",
            "taskId",
        ],
    );
    if let Some(session) = session {
        if let Some(project) = arguments.project_dir.as_deref() {
            arguments.host.scope(project);
        }
        let base = format!("{host}|{session}|{}", hook.native);
        arguments.host.claim = match hook.dedupe {
            Dedupe::Window => {
                // Separate prompts, compactions and resumes are separate events.
                let detail = text(&payload, &["prompt", "source", "user_prompt"]).unwrap_or("");
                let digest = hex::encode(&Sha256::digest(detail.as_bytes())[..8]);
                Some(Claim::new(Dedupe::Window, format!("{base}|{digest}")))
            }
            Dedupe::Session => Some(Claim::new(Dedupe::Session, base)),
            Dedupe::Turn(field) => text(&payload, &[field])
                .map(|turn| Claim::new(Dedupe::Session, format!("{base}|{turn}"))),
            Dedupe::Content => {
                arguments.host.content = Some(format!("{host}|{session}"));
                None
            }
        };
    }
    Ok(())
}
/// Read one bounded official JSON input under the caller's existing deadline.
pub async fn read(
    arguments: &mut Arguments,
    input: impl AsyncRead + Unpin,
    original: &RequestContext<'_>,
) -> io::Result<()> {
    let deadline = original.snapshot().required_deadline()?;
    arguments
        .event
        .native_name(arguments.engine)
        .map_err(|_| invalid())?;
    original.check()?;
    let maximum = original.content_limits().max_input_bytes;
    let mut bytes = Vec::new();
    let mut input = input
        .take(u64::try_from(maximum.checked_add(1).ok_or_else(invalid)?).map_err(|_| invalid())?);
    tokio::select! {
        result = input.read_to_end(&mut bytes) => { result?; },
        () = original.cancellation().cancelled() => return Err(io::ErrorKind::Interrupted.into()),
        () = tokio::time::sleep_until(deadline.into()) => return Err(io::ErrorKind::TimedOut.into()),
    }
    original.check()?;
    if bytes.len() > maximum {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    decode(arguments, &bytes)?;
    original.check()
}

/// Use Tokio's nonblocking pipe receiver for native host input on Unix.
/// Tokio's stdio reader uses an uncancellable blocking worker for an open pipe.
pub async fn read_stdin(
    arguments: &mut Arguments,
    original: &RequestContext<'_>,
) -> io::Result<()> {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return read(arguments, tokio::io::empty(), original).await;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        let file = std::fs::File::from(rustix::io::dup(&stdin)?);
        if file.metadata()?.file_type().is_fifo() {
            let input = tokio::net::unix::pipe::Receiver::from_file(file)?;
            read(arguments, input, original).await
        } else {
            read(arguments, tokio::fs::File::from_std(file), original).await
        }
    }
    #[cfg(not(unix))]
    read(arguments, tokio::io::stdin(), original).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_hook_entry::Recipient;
    use graphit_core::file_lock::Cancellation;
    use graphit_hub::native::ContentLimits;
    use serde_json::json;
    use std::time::{Duration, Instant};
    fn arguments(engine: NativeBinding, event: HookEvent, root: Option<PathBuf>) -> Arguments {
        Arguments {
            recipient: Recipient::Coordinator,
            engine,
            event,
            project_dir: root,
            task_session: None,
            task_ids: Vec::new(),
            host: HostInput::default(),
        }
    }
    fn limits() -> ContentLimits {
        ContentLimits {
            max_input_bytes: 4096,
            max_output_bytes: 4096,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 128,
        }
    }
    fn decoded(
        engine: NativeBinding,
        event: HookEvent,
        payload: Value,
        ancestors: &[&str],
    ) -> Arguments {
        let mut args = arguments(engine, event, None);
        let ancestors: Vec<String> = ancestors.iter().map(|name| (*name).to_owned()).collect();
        decode_with(
            &mut args,
            &serde_json::to_vec(&payload).unwrap(),
            &ancestors,
        )
        .unwrap();
        args
    }

    #[test]
    fn every_injecting_hook_selects_the_project_from_its_payload() {
        let root = std::env::current_dir().unwrap();
        for binding in NativeBinding::ALL {
            for hook in binding
                .spec()
                .hooks
                .events
                .iter()
                .filter(|hook| hook.wire.injects())
            {
                let payload = match binding {
                    NativeBinding::Cursor => {
                        json!({"workspace_roots":[root],"hook_event_name":hook.native,"conversation_id":"c","generation_id":"g"})
                    }
                    NativeBinding::Antigravity => {
                        json!({"workspacePaths":[root],"conversationId":"c"})
                    }
                    NativeBinding::Grok => {
                        json!({"cwd":root,"hookEventName":hook.native,"sessionId":"s"})
                    }
                    NativeBinding::Copilot => json!({"cwd":root,"sessionId":"s","timestamp":1}),
                    _ => {
                        json!({"cwd":root,"hook_event_name":hook.native,"session_id":"s","prompt":"p"})
                    }
                };
                let args = decoded(binding, hook.event, payload, &[binding.executable()]);
                assert!(!args.host.skip, "{binding} {}", hook.native);
                assert_eq!(args.engine, binding);
                assert_eq!(args.project_dir.as_ref(), Some(&root), "{binding}");
            }
        }
    }

    #[test]
    fn foreign_hosts_running_claude_hooks_answer_in_their_own_format() {
        let root = std::env::current_dir().unwrap();
        let claude = json!({"cwd":root,"hook_event_name":"SessionStart","session_id":"s","source":"startup"});
        for (ancestor, host) in [
            ("copilot", NativeBinding::Copilot),
            ("droid", NativeBinding::Droid),
            ("qodercli", NativeBinding::Qoder),
            ("codebuddy", NativeBinding::CodeBuddy),
            ("claude", NativeBinding::Claude),
        ] {
            let args = decoded(
                NativeBinding::Claude,
                HookEvent::SessionStart,
                claude.clone(),
                &["sh", ancestor],
            );
            assert_eq!(args.engine, host);
            assert!(!args.host.skip);
        }
        // Cursor runs Claude hooks with its own payload fields.
        let cursor = json!({"workspace_roots":[root],"conversation_id":"c","generation_id":"g","hook_event_name":"SessionStart"});
        let args = decoded(NativeBinding::Claude, HookEvent::SessionStart, cursor, &[]);
        assert_eq!(args.engine, NativeBinding::Cursor);
        // Copilot drops per-prompt hook output: its run of Claude's prompt hook is skipped.
        let prompt =
            json!({"cwd":root,"hook_event_name":"UserPromptSubmit","session_id":"s","prompt":"p"});
        let args = decoded(
            NativeBinding::Claude,
            HookEvent::UserPromptSubmit,
            prompt,
            &["copilot"],
        );
        assert!(args.host.skip);
        // Grok runs Claude's SessionStart hook but discards its output.
        let grok = json!({"cwd":root,"hookEventName":"SessionStart","sessionId":"s"});
        let args = decoded(NativeBinding::Claude, HookEvent::SessionStart, grok, &[]);
        assert!(args.host.skip);
    }

    #[test]
    fn the_same_host_event_claims_one_key_whichever_config_runs_it() {
        let root = std::env::current_dir().unwrap();
        let payload = json!({"cwd":root,"sessionId":"s1","timestamp":5});
        let from_claude = decoded(
            NativeBinding::Claude,
            HookEvent::SessionStart,
            payload.clone(),
            &[],
        );
        let native = decoded(
            NativeBinding::Copilot,
            HookEvent::SessionStart,
            payload,
            &[],
        );
        assert_eq!(from_claude.engine, NativeBinding::Copilot);
        assert!(from_claude.host.claim().is_some());
        assert_eq!(from_claude.host.claim(), native.host.claim());
        let dir = tempfile::tempdir().unwrap();
        assert!(super::super::dedupe::claim(
            dir.path(),
            native.host.claim().as_ref().unwrap()
        ));
        assert!(!super::super::dedupe::claim(
            dir.path(),
            from_claude.host.claim().as_ref().unwrap()
        ));
        // Cursor injects once per prompt (generation) from postToolUse.
        let tool = |generation: &str| json!({"workspace_roots":[root],"conversation_id":"c","generation_id":generation,"hook_event_name":"postToolUse"});
        let first = decoded(
            NativeBinding::Cursor,
            HookEvent::PostToolUse,
            tool("g1"),
            &[],
        );
        let again = decoded(
            NativeBinding::Cursor,
            HookEvent::PostToolUse,
            tool("g1"),
            &[],
        );
        let next = decoded(
            NativeBinding::Cursor,
            HookEvent::PostToolUse,
            tool("g2"),
            &[],
        );
        assert!(super::super::dedupe::claim(
            dir.path(),
            first.host.claim().as_ref().unwrap()
        ));
        assert!(!super::super::dedupe::claim(
            dir.path(),
            again.host.claim().as_ref().unwrap()
        ));
        assert!(super::super::dedupe::claim(
            dir.path(),
            next.host.claim().as_ref().unwrap()
        ));
        // Antigravity keeps injected steps, so only changed content is injected again.
        let agy = decoded(
            NativeBinding::Antigravity,
            HookEvent::PreInvocation,
            json!({"workspacePaths":[root],"conversationId":"c"}),
            &[],
        );
        assert!(agy.host.claim().is_none());
        let same = agy.host.content_claim("{\"injectSteps\":[]}").unwrap();
        assert!(super::super::dedupe::claim(dir.path(), &same));
        assert!(!super::super::dedupe::claim(dir.path(), &same));
        assert!(super::super::dedupe::claim(
            dir.path(),
            &agy.host.content_claim("changed").unwrap()
        ));
    }

    #[test]
    fn foreign_projects_ambiguous_roots_and_bad_json_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let foreign = temp.path().join("foreign");
        for payload in [
            json!({"hook_event_name":"SessionStart","cwd":foreign}),
            json!({"cwd":"relative"}),
            json!(null),
        ] {
            let mut args = arguments(
                NativeBinding::Claude,
                HookEvent::SessionStart,
                Some(root.clone()),
            );
            assert_eq!(
                decode_with(&mut args, &serde_json::to_vec(&payload).unwrap(), &[])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        let mut cursor = arguments(NativeBinding::Cursor, HookEvent::SessionStart, None);
        assert!(
            decode_with(
                &mut cursor,
                &serde_json::to_vec(&json!({"workspace_roots":[root,foreign]})).unwrap(),
                &[]
            )
            .is_err()
        );
        let mut unsupported = arguments(NativeBinding::Copilot, HookEvent::UserPromptSubmit, None);
        assert!(decode_with(&mut unsupported, b"{}", &[]).is_err());
        assert!(decode_with(&mut cursor, b"{invalid", &[]).is_err());
    }

    #[tokio::test]
    async fn input_bytes_and_pending_reads_keep_the_original_limit_and_cancellation() {
        let cancel = Cancellation::default();
        let original =
            RequestContext::new(limits(), &cancel, Instant::now() + Duration::from_secs(5))
                .unwrap();
        let mut args = arguments(NativeBinding::KiroV3, HookEvent::SessionStart, None);
        let oversized = vec![b' '; 4097];
        assert_eq!(
            read(&mut args, oversized.as_slice(), &original)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::FileTooLarge
        );
        let (input, _held) = tokio::io::duplex(16);
        cancel.cancel();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(8), read(&mut args, input, &original))
                .await
                .expect("cancelled hook input remained pending")
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }
}
