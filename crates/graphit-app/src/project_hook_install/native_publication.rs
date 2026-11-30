//! Kiro's MCP entry, published with the shared native writer next to its coordinator profile.
use super::*;
use graphit_hub::native::mcp_config::NativeMcpPlan;

pub(crate) fn publish_mcp(
    resources: &InstallResources<'_>,
    input: &HookRequest,
    root: &Path,
    core: &ArtifactStore,
    mcp: Option<&NativeMcpPlan>,
    original: &RequestContext<'_>,
    before: &impl Fn() -> io::Result<()>,
) -> io::Result<Option<String>> {
    let Some(plan) = mcp else {
        return Ok(None);
    };
    let path = if input.binding == NativeBinding::Kimi {
        root.join("mcp.json")
    } else {
        root.join(
            plan.project_config_path()
                .ok_or(io::ErrorKind::InvalidInput)?,
        )
    };
    if input.operation == HookOperation::Remove {
        before()?;
        match fs::metadata(path.parent().ok_or(io::ErrorKind::InvalidInput)?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Some("Unchanged".into()));
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    before()?;
    fs::create_dir_all(parent)?;
    before()?;
    let shared = SharedDocumentStore::open(&parent.join(".graphit-shared-documents"))?;
    let mut writer = shared.writer(
        parent,
        path.file_name()
            .and_then(OsStr::to_str)
            .ok_or(io::ErrorKind::InvalidInput)?,
        core,
        resources.policy.native_install.hub.shared(),
        original,
    )?;
    before()?;
    let change = match input.operation {
        HookOperation::Install => writer.sync(plan)?,
        HookOperation::Remove => writer.remove(plan)?,
    };
    before()?;
    Ok(Some(format!("{change:?}")))
}
