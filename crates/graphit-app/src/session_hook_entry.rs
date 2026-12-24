//! CLI transport for the native host hook context.
mod input;
use crate::project_hook_context::TaskContextSelection;
use graphit_core::{native_path::NativePath, project_paths::InstallationPaths};
use graphit_hub::agents::HookEvent;
use graphit_hub::{
    native::NativeBinding,
    policy::{HubResourcePolicy, RequestContext, ResourceSetting},
};
pub use input::{HostInput, read as read_host_input, read_stdin as read_host_stdin};
mod dedupe;
use rmcp::model::CallToolRequestParams;
use serde::Serialize;
use std::{
    io::{self, Write},
    path::PathBuf,
};

#[derive(Clone, Copy, Default, clap::ValueEnum, PartialEq, Eq)]
pub enum Recipient {
    #[default]
    Coordinator,
    Role,
}

#[derive(clap::Args)]
pub struct Arguments {
    /// Explicitly select the authenticated managed-role transport.
    #[arg(long, value_enum, default_value = "coordinator")]
    pub recipient: Recipient,
    /// The agent whose hook config runs this command. The real host is detected from the
    /// hook payload when another agent runs the same config.
    #[arg(long)]
    pub engine: NativeBinding,
    #[arg(long)]
    pub event: HookEvent,
    /// Select a retained local project; this path grants no access.
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    /// Explicit Graphit session to recover; host session IDs grant no access.
    #[arg(long)]
    pub task_session: Option<String>,
    /// Explicit Graphit task in the selected session. Repeat to select more tasks.
    #[arg(long = "task-id", requires = "task_session")]
    pub task_ids: Vec<String>,
    /// What the host payload revealed: the session and the dedupe key.
    #[arg(skip)]
    pub host: input::HostInput,
}

#[derive(Serialize)]
struct Input<'a> {
    engine: NativeBinding,
    event: HookEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_dir: Option<NativePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_context: Option<TaskContextSelection>,
}

pub fn prepare(
    installation: &InstallationPaths,
    arguments: &Arguments,
    version: Option<&str>,
    original: &RequestContext<'_>,
) -> io::Result<CallToolRequestParams> {
    original.snapshot().required_deadline()?;
    arguments
        .event
        .native_name(arguments.engine)
        .map_err(io::Error::other)?;
    if arguments.recipient == Recipient::Role
        && (arguments.task_session.is_some() || !arguments.task_ids.is_empty())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Task hook context requires the Coordinator recipient",
        ));
    }
    let task_context = match &arguments.task_session {
        Some(session_id) => {
            let selection: TaskContextSelection = serde_json::from_value(serde_json::json!({
                "session_id": session_id, "task_ids": arguments.task_ids,
            }))
            .map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "Task hook selection invalid")
            })?;
            selection.validate(original).map_err(io::Error::other)?;
            Some(selection)
        }
        None if arguments.task_ids.is_empty() => None,
        None => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Task IDs require a Graphit session",
            ));
        }
    };
    // The managed-role launcher owns these transient transport inputs. Presence
    // only denies Root loading; it never authenticates a Role or grants access.
    if arguments.recipient == Recipient::Coordinator
        && [
            "GRAPHIT_ROLE_BEARER",
            "GRAPHIT_ROLE_REFERENCE",
            "GRAPHIT_ROLE_SELECTION",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Root session hook is unavailable in a managed-role transport context",
        ));
    }
    if arguments.recipient == Recipient::Role
        && [
            "GRAPHIT_ROLE_BEARER",
            "GRAPHIT_ROLE_REFERENCE",
            "GRAPHIT_ROLE_SELECTION",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_none())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Role hook requires complete run transport",
        ));
    }
    let serde_json::Value::Object(input) = serde_json::to_value(Input {
        engine: arguments.engine,
        event: arguments.event,
        project_dir: arguments
            .project_dir
            .clone()
            .map(NativePath::new)
            .transpose()?,
        project_version: version,
        task_context,
    })
    .map_err(io::Error::other)?
    else {
        unreachable!("typed hook input object")
    };
    if arguments.recipient == Recipient::Role {
        let arguments = serde_json::json!({
            "selection": {"project_dir": input.get("project_dir"), "project_version": input.get("project_version")},
            "input": {"engine":input["engine"], "event":input["event"]},
        });
        let name = installation.brand().mcp_tool_name(&["session", "hook"])?;
        Ok(CallToolRequestParams::new(name)
            .with_arguments(arguments.as_object().expect("typed hook envelope").clone()))
    } else {
        Ok(CallToolRequestParams::new("graphit_session_hook").with_arguments(input))
    }
}

/// The version a managed-role run pinned in its transport selection
/// (`GRAPHIT_ROLE_SELECTION`). Role hooks use it, so a role run on a selected version gets
/// that version's context even when another one is checked out; other hooks use the checkout.
pub fn role_version(selection: Option<&std::ffi::OsStr>) -> Option<String> {
    let selection: serde_json::Value = serde_json::from_str(selection?.to_str()?).ok()?;
    Some(selection.get("project_version")?.as_str()?.to_owned())
}

/// Whether this invocation should run: false when the detected host cannot inject this
/// event or another config already injected the same context.
pub fn admitted(installation: &InstallationPaths, arguments: &Arguments) -> bool {
    !arguments.host.skip
        && arguments
            .host
            .claim
            .as_ref()
            .is_none_or(|claim| dedupe::claim(&installation.root().join("hook-claims"), claim))
}

pub async fn call(
    installation: &InstallationPaths,
    host: &HostInput,
    recipient: Recipient,
    prepared: CallToolRequestParams,
    policy: &HubResourcePolicy,
    original: &RequestContext<'_>,
    output: &mut impl Write,
) -> io::Result<()> {
    let deadline = original.snapshot().required_deadline()?;
    let address = crate::source_entry::address(installation, original).await?;
    let client = reqwest::Client::new();
    let result = if recipient == Recipient::Role {
        let proxy = crate::role_proxy::RoleProxy::from_environment(
            address,
            client,
            policy.content(),
            policy.projection(),
            std::time::Duration::from_millis(
                policy.limit(ResourceSetting::RequestDeadlineMs).value,
            ),
            original,
        )
        .await?;
        let result = proxy.call_tool_original(prepared, original).await;
        let joined = proxy.shutdown().await;
        let result = result?;
        joined?;
        result
    } else {
        let connection =
            crate::ast_source::connect_admin(installation, address, &client, original, ()).await?;
        let result = tokio::select! {
            result = connection.peer().call_tool(prepared) => result.map_err(io::Error::other),
            () = original.cancellation().cancelled() => Err(io::ErrorKind::Interrupted.into()),
            () = tokio::time::sleep_until(deadline.into()) => Err(io::ErrorKind::TimedOut.into()),
        };
        let joined = connection.cancel().await.map_err(io::Error::other);
        let result = result?;
        joined?;
        result
    };
    original.snapshot().check()?;
    if result.is_error == Some(true) {
        // The service answers `{error:{code,message}}`; its message names the cause.
        let reason = result
            .content
            .first()
            .and_then(|content| content.as_text())
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text.text).ok())
            .and_then(|value| value["error"]["message"].as_str().map(str::to_owned));
        return Err(io::Error::other(match reason {
            Some(reason) => format!("Session hook service rejected the request: {reason}"),
            None => "Session hook service rejected the request".to_owned(),
        }));
    }
    let text = if let [content] = result.content.as_slice() {
        content.as_text()
    } else {
        None
    }
    .ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Session hook response requires one text payload",
        )
    })?;
    if text.text.len() > policy.content().max_output_bytes {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(claim) = host.content_claim(&text.text)
        && !dedupe::claim(&installation.root().join("hook-claims"), &claim)
    {
        return original.snapshot().check();
    }
    output.write_all(text.text.as_bytes())?;
    output.flush()?;
    original.snapshot().check()
}

/// The context of a global install's hook in a folder that is no Graphit project: the
/// coordinator mandates once per session, nothing on later prompts. Nothing here needs the
/// daemon or a project.
pub fn outside_project(
    installation: &InstallationPaths,
    arguments: &Arguments,
    policy: &HubResourcePolicy,
    original: &RequestContext<'_>,
    output: &mut impl Write,
) -> io::Result<()> {
    let (binding, event) = (arguments.engine, arguments.event);
    let delivers = event.accepts_context(binding).map_err(io::Error::other)?
        && !matches!(event, HookEvent::UserPromptSubmit);
    let limit = policy.content().max_output_bytes;
    let context = graphit_runtime::OutputContext::new(
        graphit_runtime::OutputLimits {
            max_context_bytes: limit,
            max_output_bytes: limit,
        },
        original.snapshot(),
    )
    .map_err(io::Error::other)?;
    let mandates;
    let message = if delivers {
        mandates = crate::global_install::mandates(installation.brand(), original.snapshot())?;
        graphit_runtime::OutputMessage::Context(&mandates)
    } else {
        graphit_runtime::OutputMessage::Quiet
    };
    let encoded = graphit_runtime::encode(binding, event, message, &context)
        .map_err(io::Error::other)?
        .into_bytes();
    if delivers
        && let Some(claim) = arguments
            .host
            .content_claim(&String::from_utf8_lossy(&encoded))
        && !dedupe::claim(&installation.root().join("hook-claims"), &claim)
    {
        return original.snapshot().check();
    }
    output.write_all(&encoded)?;
    output.flush()?;
    original.snapshot().check()
}
