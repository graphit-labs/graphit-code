//! Hook artifacts: one Git hook file named `<name>.<event>`, kept in the checkout's
//! `<brand>/hooks` folder and run through the project's `githooks` configuration.
use graphit_core::{
    config::{ConfigKey, ConfigMutation, ConfigStore},
    file_lock::Cancellation,
    git_hooks::{self, Event},
    project_paths::ProjectPaths,
};
use std::{collections::BTreeMap, io, path::Path, time::Duration};

/// The checkout folder, under the brand directory, that holds installed hook files.
pub const DIRECTORY: &str = "hooks";
const CONFIG_KEY: &str = "githooks";

/// The Git event a hook file name ends in. The name before the event must not be empty.
pub fn event(name: &str) -> io::Result<Event> {
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .and_then(|(_, event)| event.parse().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "hook artifact {name:?} must be named <name>.<event>, where <event> is a Git \
                     hook such as pre-commit or pre-push"
                ),
            )
        })
}

/// The `githooks` command that runs an installed hook file from the checkout root.
pub fn command(brand_directory: &str, file: &str) -> io::Result<String> {
    shlex::try_join(["bash", &format!("./{brand_directory}/{DIRECTORY}/{file}")])
        .map_err(|_| io::ErrorKind::InvalidInput.into())
}

/// The payload's one hook file: the only top-level regular file ending in `.<event>`.
pub fn payload_file(directory: &Path, event: Event) -> io::Result<String> {
    let mut found = None;
    for item in std::fs::read_dir(directory)? {
        let item = item?;
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !item.file_type()?.is_file() || self::event(&name).ok() != Some(event) {
            continue;
        }
        if found.replace(name).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "a hook artifact holds one file ending in .{}; this payload has several",
                    event.as_str()
                ),
            ));
        }
    }
    found.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a hook artifact holds one file ending in .{}; this payload has none",
                event.as_str()
            ),
        )
    })
}

/// Append `command` under `event` unless it is already listed. Other entries stay as written.
pub fn add(
    hooks: &mut BTreeMap<String, Vec<String>>,
    event: Event,
    command: &str,
) -> io::Result<()> {
    let commands = hooks.entry(event.as_str().to_owned()).or_default();
    if commands.iter().any(|existing| existing == command) {
        return Ok(());
    }
    if matches!(event, Event::ProcReceive | Event::FsmonitorWatchman) && !commands.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "githooks.{} already runs a command and this event takes one; remove it to \
                 install this hook artifact",
                event.as_str()
            ),
        ));
    }
    commands.push(command.to_owned());
    Ok(())
}

/// Remove exactly `command` under `event`, then the event and the map when they become empty.
pub fn remove(hooks: &mut BTreeMap<String, Vec<String>>, event: Event, command: &str) {
    if let Some(commands) = hooks.get_mut(event.as_str()) {
        commands.retain(|existing| existing != command);
        if commands.is_empty() {
            hooks.remove(event.as_str());
        }
    }
}

/// Record the installed hook file in the project's `githooks`. A project value replaces the
/// global one as a whole, so global hooks are never copied in.
pub fn register(
    project: &ProjectPaths,
    file: &str,
    timeout: Duration,
    cancellation: &Cancellation,
) -> io::Result<bool> {
    let event = event(file)?;
    let command = command(project.brand().directory(), file)?;
    edit(project, timeout, cancellation, |hooks| {
        add(hooks, event, &command)
    })
}

/// Drop the installed hook file's entry from the project's `githooks`, leaving the rest.
pub fn unregister(
    project: &ProjectPaths,
    file: &str,
    timeout: Duration,
    cancellation: &Cancellation,
) -> io::Result<bool> {
    let event = event(file)?;
    let command = command(project.brand().directory(), file)?;
    edit(project, timeout, cancellation, |hooks| {
        remove(hooks, event, &command);
        Ok(())
    })
}

fn edit(
    project: &ProjectPaths,
    timeout: Duration,
    cancellation: &Cancellation,
    change: impl FnOnce(&mut BTreeMap<String, Vec<String>>) -> io::Result<()>,
) -> io::Result<bool> {
    let key = ConfigKey::new(CONFIG_KEY)?;
    let mut writer = ConfigStore::project(project)?.writer(timeout, cancellation)?;
    let current: BTreeMap<String, Vec<String>> = writer.load()?.get(&key)?.unwrap_or_default();
    let mut hooks = current.clone();
    change(&mut hooks)?;
    if hooks == current {
        return Ok(false);
    }
    git_hooks::commands(hooks.clone())?;
    writer.apply([if hooks.is_empty() {
        ConfigMutation::Unset { key }
    } else {
        ConfigMutation::Set {
            key,
            value: serde_json::to_value(hooks).map_err(io::Error::other)?,
        }
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_end_in_a_git_event_after_a_nonempty_name() {
        assert_eq!(event("xpto.pre-commit").unwrap(), Event::PreCommit);
        assert_eq!(event("lint.check.pre-push").unwrap(), Event::PrePush);
        for bad in [
            "pre-commit",
            ".pre-commit",
            "xpto.precommit",
            "xpto",
            "xpto.pre-commit.",
        ] {
            let error = event(bad).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains("<name>.<event>"), "{error}");
        }
        assert_eq!(
            command(".graphit", "xpto.pre-commit").unwrap(),
            "bash ./.graphit/hooks/xpto.pre-commit"
        );
        assert_eq!(
            command(".graphit", "my hook.pre-commit").unwrap(),
            "bash './.graphit/hooks/my hook.pre-commit'"
        );
    }

    #[test]
    fn managed_entries_are_appended_and_removed_without_touching_others() {
        let mut hooks = BTreeMap::from([("pre-commit".to_owned(), vec!["make lint".to_owned()])]);
        let ours = "bash ./.graphit/hooks/xpto.pre-commit";
        add(&mut hooks, Event::PreCommit, ours).unwrap();
        add(&mut hooks, Event::PreCommit, ours).unwrap();
        add(
            &mut hooks,
            Event::PrePush,
            "bash ./.graphit/hooks/x.pre-push",
        )
        .unwrap();
        assert_eq!(hooks["pre-commit"], ["make lint", ours]);
        remove(&mut hooks, Event::PreCommit, ours);
        remove(
            &mut hooks,
            Event::PrePush,
            "bash ./.graphit/hooks/x.pre-push",
        );
        assert_eq!(
            hooks,
            BTreeMap::from([("pre-commit".to_owned(), vec!["make lint".to_owned()])])
        );
        remove(&mut hooks, Event::PreCommit, "make lint");
        assert!(hooks.is_empty());

        let mut single = BTreeMap::from([("proc-receive".to_owned(), vec!["mine".to_owned()])]);
        let error = add(
            &mut single,
            Event::ProcReceive,
            "bash ./.graphit/hooks/a.proc-receive",
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(single["proc-receive"], ["mine"]);
        let mut empty = BTreeMap::new();
        add(
            &mut empty,
            Event::ProcReceive,
            "bash ./.graphit/hooks/a.proc-receive",
        )
        .unwrap();
    }

    #[test]
    fn the_payload_has_exactly_one_file_for_its_event() {
        let directory = tempfile::tempdir().unwrap();
        let error = payload_file(directory.path(), Event::PreCommit).unwrap_err();
        assert!(error.to_string().contains("has none"), "{error}");
        std::fs::write(directory.path().join("README.md"), "notes").unwrap();
        std::fs::write(directory.path().join("lint.pre-push"), "#!/bin/sh").unwrap();
        assert!(payload_file(directory.path(), Event::PreCommit).is_err());
        std::fs::write(directory.path().join("lint.pre-commit"), "#!/bin/sh").unwrap();
        assert_eq!(
            payload_file(directory.path(), Event::PreCommit).unwrap(),
            "lint.pre-commit"
        );
        std::fs::write(directory.path().join("other.pre-commit"), "#!/bin/sh").unwrap();
        let error = payload_file(directory.path(), Event::PreCommit).unwrap_err();
        assert!(error.to_string().contains("several"), "{error}");
    }
}
