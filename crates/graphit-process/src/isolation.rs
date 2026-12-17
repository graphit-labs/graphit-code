//! Keeping one person's agent from reading another's secrets on a shared server.
//!
//! Every agent runs as the same system user, so `/proc/<pid>/environ` of one run would be
//! readable by the next. A child spawned in its own Landlock domain cannot inspect a process
//! outside that domain: not other runs, not this daemon. Landlock applies to a thread and what
//! it spawns, so the child starts from a thread that restricted itself.
use std::io;

/// How a child is separated from the other processes of its user.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Isolation {
    #[default]
    None,
    /// Its own Landlock domain where the kernel has one (Linux 6.12, or 5.19 unless
    /// `mounts`); elsewhere the child starts as with `None` (see [`Isolation::enforced`]).
    Domain {
        /// The program mounts filesystems to build its own sandbox, which domains before
        /// Linux 6.12 forbid.
        mounts: bool,
    },
}
impl Isolation {
    /// Whether a child asking for this isolation gets it on this machine.
    pub fn enforced(self) -> bool {
        match self {
            Self::None => false,
            Self::Domain { mounts } => {
                std::thread::scope(|scope| scope.spawn(|| restrict(mounts)).join().unwrap_or(false))
            }
        }
    }
    /// Run `spawn` so the process it starts has this isolation.
    pub(crate) fn spawn<T: Send>(
        self,
        spawn: impl FnOnce() -> io::Result<T> + Send,
    ) -> io::Result<T> {
        let Self::Domain { mounts } = self else {
            return spawn();
        };
        let runtime = tokio::runtime::Handle::try_current().ok();
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _entered = runtime.as_ref().map(tokio::runtime::Handle::enter);
                    restrict(mounts);
                    spawn()
                })
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("the spawning thread failed")))
        })
    }
}

/// Puts the calling thread in a new domain; `false` when the kernel cannot.
#[cfg(target_os = "linux")]
fn restrict(mounts: bool) -> bool {
    linux::scoped().is_ok() || (!mounts && linux::files())
}
#[cfg(not(target_os = "linux"))]
fn restrict(_: bool) -> bool {
    false
}

#[cfg(target_os = "linux")]
mod linux {
    use landlock::{
        AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
        RulesetCreatedAttr, RulesetError, Scope,
    };

    fn strict() -> Ruleset {
        Ruleset::default().set_compatibility(CompatLevel::HardRequirement)
    }
    /// A domain that only keeps signals inside its own process tree.
    pub(super) fn scoped() -> Result<(), RulesetError> {
        strict()
            .scope(Scope::Signal)?
            .create()?
            .restrict_self()
            .map(drop)
    }
    /// A domain for kernels without scopes. It has to handle a file right, so it handles moving
    /// files between directories and allows that everywhere.
    pub(super) fn files() -> bool {
        let Ok(root) = PathFd::new("/") else {
            return false;
        };
        strict()
            .handle_access(AccessFs::Refer)
            .and_then(Ruleset::create)
            .and_then(|ruleset| ruleset.add_rule(PathBeneath::new(root, AccessFs::Refer)))
            .and_then(|ruleset| ruleset.restrict_self())
            .is_ok()
    }

    #[cfg(test)]
    mod tests {
        /// The older domain hides this process too and still moves files between directories.
        #[test]
        fn the_domain_without_scopes_hides_other_processes() {
            let dir = tempfile::TempDir::new().unwrap();
            let (from, to) = (dir.path().join("a"), dir.path().join("b"));
            for path in [&from, &to] {
                std::fs::create_dir(path).unwrap();
            }
            std::fs::write(from.join("file"), b"x").unwrap();
            let environ = format!("/proc/{}/environ", std::process::id());
            assert!(std::fs::read(&environ).is_ok());
            let child = std::process::Command::new("sleep").arg("5").spawn();
            let mut child = child.unwrap();
            let sibling = format!("/proc/{}/environ", child.id());
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    assert!(super::files());
                    assert!(std::fs::read(&sibling).is_err());
                    std::fs::rename(from.join("file"), to.join("file")).unwrap();
                });
            });
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}
