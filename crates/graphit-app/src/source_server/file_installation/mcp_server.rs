//! MCP server artifacts in a project: the synced folder first, then the record, then the
//! agents' entries. A payload that is not a server folder stays a config-only MCP server,
//! which has no installer.
use super::*;
use crate::mcp_server::{self as server, Uv};

#[allow(clippy::too_many_arguments)]
pub(super) fn install(
    state: &State,
    input: &ProjectionOptions<'_>,
    source: &SourceRef,
    coordinator: &ScopedCoordinator,
    previous: Option<&Path>,
    context: (&RequestContext<'_>, &dyn Fn() -> io::Result<()>),
    record: &dyn Fn() -> io::Result<PublicationOutcome>,
    effects: &mut Value,
) -> io::Result<PublicationOutcome> {
    install_project(
        state,
        input,
        source,
        coordinator,
        previous,
        context,
        record,
        effects,
    )
    .map_err(server::failure)
}
#[allow(clippy::too_many_arguments)]
fn install_project(
    state: &State,
    input: &ProjectionOptions<'_>,
    source: &SourceRef,
    coordinator: &ScopedCoordinator,
    previous: Option<&Path>,
    (request, check): (&RequestContext<'_>, &dyn Fn() -> io::Result<()>),
    record: &dyn Fn() -> io::Result<PublicationOutcome>,
    effects: &mut Value,
) -> io::Result<PublicationOutcome> {
    let payload = source.directory().as_path();
    if !server::is_server_payload(payload) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "this MCP artifact is not a server folder ({} and {}); only MCP server \
                 artifacts install",
                graphit_hub::mcp_server::SCRIPT,
                graphit_hub::mcp_server::LOCK
            ),
        ));
    }
    let project = coordinator
        .project_paths()
        .ok_or(io::ErrorKind::Unsupported)?;
    if input.entry_name.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an MCP server artifact takes no entry name; --alias names its folder and entries",
        ));
    }
    let name = input.alias.unwrap_or_else(|| source.id().basename());
    graphit_hub::mcp_server::validate_name(name)?;
    check()?;
    let uv = Uv::locate(
        request.snapshot().required_deadline()?,
        request.cancellation(),
    )?;
    let folder = server::install_folder(
        &server::project_folder(project),
        name,
        payload,
        previous,
        &uv,
    )?;
    effects["mcp"] = json!({"name": name, "folder": folder});
    check()?;
    let outcome = record()?;
    let binding = input.binding.unwrap_or(state.policy.binding);
    let agents = server::agents(project, [binding])?;
    effects["mcp"]["entries"] =
        server::write_entries(&state.policy.installation, project, name, &agents)?;
    check()?;
    Ok(outcome)
}

/// Install the folder of a global MCP server artifact in the installation; agents of a
/// project get its entries with `graphit mcp add <name>`. Other MCP payloads are left to the
/// cache record as before.
pub(super) fn install_global(
    state: &State,
    source: &SourceRef,
    previous: Option<&Path>,
    request: &RequestContext<'_>,
    effects: &mut Value,
) -> io::Result<()> {
    install_cached(state, source, previous, request, effects).map_err(server::failure)
}
fn install_cached(
    state: &State,
    source: &SourceRef,
    previous: Option<&Path>,
    request: &RequestContext<'_>,
    effects: &mut Value,
) -> io::Result<()> {
    let payload = source.directory().as_path();
    if source.artifact_type() != ArtifactType::Mcp || !server::is_server_payload(payload) {
        return Ok(());
    }
    let name = source.id().basename();
    let uv = Uv::locate(
        request.snapshot().required_deadline()?,
        request.cancellation(),
    )?;
    let folder = server::install_folder(
        &server::global_folder(&state.policy.installation),
        name,
        payload,
        previous,
        &uv,
    )?;
    effects["mcp"] = json!({"name": name, "folder": folder});
    Ok(())
}

/// Remove the folder and exactly the entries a project MCP server install wrote.
pub(in crate::source_server) fn remove(
    state: &State,
    project: &graphit_core::project_paths::ProjectPaths,
    name: &str,
    effects: &mut Value,
) -> io::Result<()> {
    let entries = server::remove_entries(&state.policy.installation, project, name)
        .map_err(server::failure)?;
    let removed =
        server::remove_folder(&server::project_folder(project), name).map_err(server::failure)?;
    effects["mcp"] = json!({"name": name, "folder_removed": removed, "entries": entries});
    Ok(())
}

/// Remove a global MCP server folder.
pub(in crate::source_server) fn remove_global(
    state: &State,
    name: &str,
    effects: &mut Value,
) -> io::Result<()> {
    let removed = server::remove_folder(&server::global_folder(&state.policy.installation), name)
        .map_err(server::failure)?;
    effects["mcp"] = json!({"name": name, "folder_removed": removed});
    Ok(())
}
