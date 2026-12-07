//! Hook artifacts: one Git hook file named `<name>.<event>.sh` (a shell script) or
//! `<name>.<event>.md` (instructions Graphit's default agent checks), kept in the checkout's
//! `<brand>/hooks` folder and run through the project's `githooks` configuration.
use graphit_core::{
    brand::Brand,
    config::{ConfigKey, ConfigMutation, ConfigStore},
    file_lock::Cancellation,
    git_hooks::{self, Event},
    project_paths::ProjectPaths,
};
use std::{collections::BTreeMap, io, path::Path, time::Duration};

/// The checkout folder, under the brand directory, that holds installed hook files.
pub const DIRECTORY: &str = "hooks";
const CONFIG_KEY: &str = "githooks";

/// How a hook file runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Runner {
    /// `.sh`: run with `bash`.
    Shell,
    /// `.md`: instructions for the default agent, run with `<brand> hook run`.
    Agent,
}
impl Runner {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Shell => "sh",
            Self::Agent => "md",
        }
    }
}

/// A valid hook file name: its Git event and how it runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HookName {
    pub event: Event,
    pub runner: Runner,
}

/// Parse `<name>.<event>.sh` or `<name>.<event>.md`; the name before the event must not be
/// empty. Agent hooks cannot own the interactive `proc-receive` or `fsmonitor-watchman`
/// protocols.
pub fn parse(name: &str) -> io::Result<HookName> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "hook artifact {name:?} must be named <name>.<event>.sh (a shell script) or \
                 <name>.<event>.md (instructions for the agent), where <event> is a Git hook \
                 such as pre-commit or pre-push"
            ),
        )
    };
    let (rest, extension) = name.rsplit_once('.').ok_or_else(invalid)?;
    let runner = match extension {
        "sh" => Runner::Shell,
        "md" => Runner::Agent,
        _ => return Err(invalid()),
    };
    let event = rest
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .and_then(|(_, event)| event.parse::<Event>().ok())
        .ok_or_else(invalid)?;
    if runner == Runner::Agent && matches!(event, Event::ProcReceive | Event::FsmonitorWatchman) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "hook artifact {name:?}: {} speaks a protocol with Git, so it takes a .sh \
                 script, not agent instructions",
                event.as_str()
            ),
        ));
    }
    Ok(HookName { event, runner })
}

/// The `githooks` command that runs an installed hook file from the checkout root. A shell
/// hook runs its file with `bash`; an agent hook runs `<brand> hook run <name>` with Git's
/// hook arguments, and that command finds the installed hook by its name.
pub fn command(brand: &Brand, file: &str) -> io::Result<String> {
    let invalid = |_| io::Error::from(io::ErrorKind::InvalidInput);
    match parse(file)?.runner {
        Runner::Shell => {
            let path = format!("./{}/{DIRECTORY}/{file}", brand.directory());
            shlex::try_join(["bash", &path]).map_err(invalid)
        }
        Runner::Agent => shlex::try_join([brand.binary_name(), "hook", "run", file])
            .map(|command| format!("{command} \"$@\""))
            .map_err(invalid),
    }
}

/// The payload's one hook file: the only top-level regular file named for this event and
/// runner.
pub fn payload_file(directory: &Path, hook: HookName) -> io::Result<String> {
    let suffix = format!(".{}.{}", hook.event.as_str(), hook.runner.extension());
    let mut found = None;
    for item in std::fs::read_dir(directory)? {
        let item = item?;
        let Some(name) = item.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !item.file_type()?.is_file() || self::parse(&name).ok() != Some(hook) {
            continue;
        }
        if found.replace(name).is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "a hook artifact holds one file ending in {suffix}; this payload has several"
                ),
            ));
        }
    }
    found.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("a hook artifact holds one file ending in {suffix}; this payload has none"),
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
    let event = parse(file)?.event;
    let command = command(project.brand(), file)?;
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
    let event = parse(file)?.event;
    let command = command(project.brand(), file)?;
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
    fn names_end_in_a_git_event_and_sh_or_md() {
        assert_eq!(
            parse("xpto.pre-commit.sh").unwrap(),
            HookName {
                event: Event::PreCommit,
                runner: Runner::Shell
            }
        );
        assert_eq!(
            parse("lint.check.pre-push.md").unwrap(),
            HookName {
                event: Event::PrePush,
                runner: Runner::Agent
            }
        );
        for bad in [
            "xpto.pre-commit",
            "pre-commit.sh",
            ".pre-commit.sh",
            "xpto.precommit.sh",
            "xpto.sh",
            "xpto.pre-commit.py",
            "xpto.pre-commit.sh.",
            "xpto.pre-commit.SH",
        ] {
            let error = parse(bad).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(error.to_string().contains("<name>.<event>.sh"), "{error}");
        }
        assert!(parse("x.proc-receive.sh").is_ok());
        let error = parse("x.proc-receive.md").unwrap_err();
        assert!(error.to_string().contains("protocol"), "{error}");
        assert!(parse("x.fsmonitor-watchman.md").is_err());
    }

    #[test]
    fn shell_hooks_run_with_bash_and_agent_hooks_through_graphit() {
        let brand = Brand::default();
        assert_eq!(
            command(&brand, "xpto.pre-commit.sh").unwrap(),
            "bash ./.graphit/hooks/xpto.pre-commit.sh"
        );
        assert_eq!(
            command(&brand, "my hook.pre-commit.sh").unwrap(),
            "bash './.graphit/hooks/my hook.pre-commit.sh'"
        );
        assert_eq!(
            command(&brand, "review.pre-push.md").unwrap(),
            "graphit hook run review.pre-push.md \"$@\""
        );
        assert_eq!(
            command(&brand, "my review.pre-push.md").unwrap(),
            "graphit hook run 'my review.pre-push.md' \"$@\""
        );
        assert!(command(&brand, "xpto.pre-commit").is_err());
    }

    #[test]
    fn managed_entries_are_appended_and_removed_without_touching_others() {
        let mut hooks = BTreeMap::from([("pre-commit".to_owned(), vec!["make lint".to_owned()])]);
        let ours = "bash ./.graphit/hooks/xpto.pre-commit.sh";
        add(&mut hooks, Event::PreCommit, ours).unwrap();
        add(&mut hooks, Event::PreCommit, ours).unwrap();
        let agent = "graphit hook run x.pre-push.md \"$@\"";
        add(&mut hooks, Event::PrePush, agent).unwrap();
        assert_eq!(hooks["pre-commit"], ["make lint", ours]);
        remove(&mut hooks, Event::PreCommit, ours);
        remove(&mut hooks, Event::PrePush, agent);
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
            "bash ./.graphit/hooks/a.proc-receive.sh",
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(single["proc-receive"], ["mine"]);
        let mut empty = BTreeMap::new();
        add(
            &mut empty,
            Event::ProcReceive,
            "bash ./.graphit/hooks/a.proc-receive.sh",
        )
        .unwrap();
    }

    #[test]
    fn the_payload_has_exactly_one_file_for_its_event_and_runner() {
        let shell = parse("lint.pre-commit.sh").unwrap();
        let agent = parse("review.pre-commit.md").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let error = payload_file(directory.path(), shell).unwrap_err();
        assert!(error.to_string().contains("has none"), "{error}");
        std::fs::write(directory.path().join("README.md"), "notes").unwrap();
        std::fs::write(directory.path().join("lint.pre-push.sh"), "#!/bin/sh").unwrap();
        std::fs::write(directory.path().join("lint.pre-commit"), "#!/bin/sh").unwrap();
        assert!(payload_file(directory.path(), shell).is_err());
        std::fs::write(directory.path().join("lint.pre-commit.sh"), "#!/bin/sh").unwrap();
        assert_eq!(
            payload_file(directory.path(), shell).unwrap(),
            "lint.pre-commit.sh"
        );
        assert!(payload_file(directory.path(), agent).is_err());
        std::fs::write(directory.path().join("review.pre-commit.md"), "Check").unwrap();
        assert_eq!(
            payload_file(directory.path(), agent).unwrap(),
            "review.pre-commit.md"
        );
        std::fs::write(directory.path().join("other.pre-commit.sh"), "#!/bin/sh").unwrap();
        let error = payload_file(directory.path(), shell).unwrap_err();
        assert!(error.to_string().contains("several"), "{error}");
    }
}
