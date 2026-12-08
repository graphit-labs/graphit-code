//! Forget a project no checkout uses: its inventory entry and its local record data.
//!
//! `remove` withdraws a checkout but keeps the project's records, which may be the only copy
//! of its history. Forgetting is the explicit, confirmed step that deletes them. Records a
//! Broker keeps remotely are not touched.
use graphit_core::{
    project_identity::ProjectId,
    project_inventory::{GlobalProjectInventory, ProjectInventoryEntry},
    project_paths::InstallationPaths,
};
use graphit_hub::policy::RequestContext;
use serde_json::{Value, json};
use std::{fs, io};

fn input(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Delete the project `selector` names (its id or its unique name) when no checkout uses it.
pub fn forget(
    installation: &InstallationPaths,
    max_document_bytes: usize,
    original: &RequestContext<'_>,
    selector: &str,
    yes: bool,
) -> io::Result<Value> {
    let binary = installation.brand().binary_name();
    let inventory = GlobalProjectInventory::at(installation, max_document_bytes)?;
    let mut writer = inventory.writer(original.snapshot())?;
    let snapshot = inventory.load(original.snapshot())?;
    let entry = select(snapshot.projects(), selector)?;
    let id = entry.identity().id();
    let name = entry.identity().metadata().name.clone();
    if let Some(checkout) = entry.checkouts().next() {
        return Err(input(format!(
            "project {name} is still used by the checkout {}; run `{binary} remove` there first",
            checkout.path().display()
        )));
    }
    let data = installation.global_path(&["projects", &id.to_string()])?;
    if !yes {
        return Err(input(format!(
            "forgetting {name} deletes its local Memory, Task, Answers, Knowledge and code index \
             in {}; this cannot be undone, so run the command again with --yes",
            data.display()
        )));
    }
    let versions: Vec<String> = entry.versions().map(str::to_owned).collect();
    for version in &versions {
        original.check()?;
        writer.remove_version(id, version)?;
    }
    let removed = match fs::remove_dir_all(&data) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    original.check()?;
    Ok(json!({
        "state": "forgotten",
        "project": {"id": id, "name": name},
        "versions": versions,
        "local_data_removed": removed,
    }))
}

fn select<'a>(
    projects: impl Iterator<Item = &'a ProjectInventoryEntry>,
    selector: &str,
) -> io::Result<&'a ProjectInventoryEntry> {
    let id = selector.parse::<ProjectId>().ok();
    let matches: Vec<_> = projects
        .filter(|entry| {
            Some(entry.identity().id()) == id || entry.identity().metadata().name == selector
        })
        .collect();
    match matches.as_slice() {
        [entry] => Ok(entry),
        [] => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no project is named or has the id {selector}"),
        )),
        _ => Err(input(format!(
            "several projects are named {selector}; pass the id from `projects list`"
        ))),
    }
}
