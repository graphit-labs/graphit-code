//! The SCIP sandbox a worker offers to repositories with SCIP on.
//!
//! SCIP indexers build repository code, so a worker runs them only in a sandbox it detects
//! at start and again before every SCIP job: gVisor (`runsc`, registered as a Docker
//! runtime) or a rootless Docker daemon (`name=rootless` in its security options), and in
//! either case a daemon that enforces memory, process and CPU limits (cgroups). A rootless
//! daemon without systemd has no cgroups and would silently discard the limits, so it does
//! not count. Without a sandbox the worker declares none, the Broker leases it no SCIP jobs, and a SCIP job it still
//! holds fails with `scip_sandbox_unavailable`; it never falls back to an unconfined run.
//! The job daemon then confines every container (see `foreground_ast_sources::scip::Sandbox`).
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

/// `indexing.scip.sandbox`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SandboxMode {
    /// gVisor when registered, else a rootless daemon, else none.
    Auto,
    Gvisor,
    Rootless,
    Off,
}
impl SandboxMode {
    pub fn parse(value: Option<&str>) -> io::Result<Self> {
        Ok(match value {
            None | Some("auto") => Self::Auto,
            Some("gvisor") => Self::Gvisor,
            Some("rootless") => Self::Rootless,
            Some("off") => Self::Off,
            Some(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "indexing.scip.sandbox must be auto, gvisor, rootless or off",
                ));
            }
        })
    }
}

/// `indexing.scip.*`: the sandbox, which Graphit SCIP images it runs and its limits.
#[derive(Clone, Debug)]
pub struct ScipSettings {
    pub mode: SandboxMode,
    /// `DOCKER_HOST` for the sandbox's daemon (a rootless daemon's socket); the worker's own
    /// `DOCKER_HOST` when unset.
    pub docker_host: Option<String>,
    /// Images are `<repository>-<family>:<version>`; mirrors of the Graphit images only.
    pub image_repository: String,
    pub version: String,
    /// `missing`, `never` or `always`.
    pub pull: String,
    pub memory_bytes: u64,
    pub cpus: u32,
    pub pids: u64,
    pub tmpfs_bytes: u64,
    pub timeout: Duration,
}

/// Which sandbox `docker info` offers under `mode`: `gvisor`, `rootless` or none.
pub fn decide(mode: SandboxMode, info: &serde_json::Value) -> Option<&'static str> {
    // Limits the daemon cannot apply are dropped with a warning: no limits, no sandbox.
    let limits = ["MemoryLimit", "PidsLimit", "CPUCfsQuota"]
        .iter()
        .all(|key| info[*key] == serde_json::Value::Bool(true));
    if !limits {
        return None;
    }
    let gvisor = info["Runtimes"]
        .as_object()
        .is_some_and(|runtimes| runtimes.contains_key("runsc"));
    let rootless = info["SecurityOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| option.as_str())
        .any(|option| option.split(',').any(|part| part == "name=rootless"));
    match mode {
        SandboxMode::Off => None,
        SandboxMode::Gvisor => gvisor.then_some("gvisor"),
        SandboxMode::Rootless => rootless.then_some("rootless"),
        SandboxMode::Auto if gvisor => Some("gvisor"),
        SandboxMode::Auto => rootless.then_some("rootless"),
    }
}

impl ScipSettings {
    /// The environment `docker` runs with: `PATH`, `HOME` and the daemon to use.
    pub fn docker_environment(
        &self,
        path: &OsString,
        home: &Path,
        inherited: Option<&OsString>,
    ) -> Vec<(OsString, OsString)> {
        let mut env = vec![
            ("PATH".into(), path.clone()),
            ("HOME".into(), home.as_os_str().to_owned()),
        ];
        match (&self.docker_host, inherited) {
            (Some(host), _) => env.push(("DOCKER_HOST".into(), host.into())),
            (None, Some(host)) => env.push(("DOCKER_HOST".into(), host.clone())),
            (None, None) => {}
        }
        env
    }

    /// Asks the daemon what it offers; any failure means no sandbox.
    pub async fn detect(
        &self,
        docker: Option<&PathBuf>,
        environment: &[(OsString, OsString)],
    ) -> Option<&'static str> {
        if self.mode == SandboxMode::Off {
            return None;
        }
        let docker = docker?;
        let mut command = tokio::process::Command::new(docker);
        command
            .env_clear()
            .envs(environment.iter().map(|(k, v)| (k, v)))
            .args(["info", "--format", "{{json .}}"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(20), command.output())
            .await
            .ok()?
            .ok()
            .filter(|output| output.status.success())?;
        let info: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
        decide(self.mode, &info)
    }

    /// The job installation's `ast.scip.*` settings for `sandbox`.
    pub fn job_settings(&self, sandbox: &str) -> Vec<(&'static str, serde_json::Value)> {
        use serde_json::json;
        vec![
            ("ast.scip.enabled", json!(true)),
            ("ast.scip.sandbox.runtime", json!(sandbox)),
            ("ast.scip.sandbox.memory_bytes", json!(self.memory_bytes)),
            ("ast.scip.sandbox.cpus", json!(self.cpus)),
            ("ast.scip.sandbox.pids", json!(self.pids)),
            ("ast.scip.sandbox.tmpfs_bytes", json!(self.tmpfs_bytes)),
            (
                "ast.scip.sandbox.timeout_seconds",
                json!(self.timeout.as_secs().max(1)),
            ),
            ("ast.scip.image_repository", json!(self.image_repository)),
            ("ast.scip.version", json!(self.version)),
        ]
    }
}

/// Makes `root` readable by the sandbox's unprivileged user: `o+r` on files, `o+rx` on
/// directories, without following links. The job directory itself stays private.
#[cfg(unix)]
pub fn open_for_sandbox(root: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut stack = vec![root.to_owned()];
    while let Some(path) = stack.pop() {
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let mode = metadata.permissions().mode();
        let wanted = if metadata.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                stack.push(entry?.path());
            }
            mode | 0o005
        } else {
            mode | 0o004 | if mode & 0o100 != 0 { 0o001 } else { 0 }
        };
        if wanted != mode {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(wanted))?;
        }
    }
    Ok(())
}
#[cfg(not(unix))]
pub fn open_for_sandbox(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_gvisor_or_a_rootless_daemon_is_a_sandbox() {
        let limits = |mut info: serde_json::Value| {
            for key in ["MemoryLimit", "PidsLimit", "CPUCfsQuota"] {
                info[key] = json!(true);
            }
            info
        };
        let rootful = limits(
            json!({"SecurityOptions":["name=apparmor","name=seccomp,profile=builtin"],
            "Runtimes":{"runc":{},"io.containerd.runc.v2":{}}}),
        );
        let rootless = limits(
            json!({"SecurityOptions":["name=seccomp,profile=builtin","name=rootless"],
            "Runtimes":{"runc":{}}}),
        );
        let gvisor =
            limits(json!({"SecurityOptions":["name=apparmor"],"Runtimes":{"runc":{},"runsc":{}}}));
        let userns = limits(json!({"SecurityOptions":["name=userns"],"Runtimes":{"runc":{}}}));
        // A rootless daemon without cgroups (no systemd) would drop every limit.
        let mut uncapped = rootless.clone();
        uncapped["MemoryLimit"] = json!(false);
        uncapped["PidsLimit"] = json!(false);
        assert_eq!(decide(SandboxMode::Rootless, &uncapped), None);
        let mut no_cpu = gvisor.clone();
        no_cpu["CPUCfsQuota"] = json!(false);
        assert_eq!(decide(SandboxMode::Auto, &no_cpu), None);
        for mode in [
            SandboxMode::Auto,
            SandboxMode::Gvisor,
            SandboxMode::Rootless,
        ] {
            assert_eq!(decide(mode, &rootful), None, "{mode:?}");
            assert_eq!(decide(mode, &userns), None, "{mode:?}");
        }
        assert_eq!(decide(SandboxMode::Auto, &rootless), Some("rootless"));
        assert_eq!(decide(SandboxMode::Auto, &gvisor), Some("gvisor"));
        assert_eq!(decide(SandboxMode::Gvisor, &rootless), None);
        assert_eq!(decide(SandboxMode::Rootless, &gvisor), None);
        assert_eq!(decide(SandboxMode::Off, &gvisor), None);
        assert_eq!(decide(SandboxMode::Auto, &json!(null)), None);
        assert!(SandboxMode::parse(Some("unsafe")).is_err());
        assert_eq!(SandboxMode::parse(None).unwrap(), SandboxMode::Auto);
    }

    #[tokio::test]
    async fn a_failing_or_missing_docker_is_no_sandbox() {
        let settings = ScipSettings {
            mode: SandboxMode::Auto,
            docker_host: Some("unix:///nonexistent.sock".into()),
            image_repository: "ghcr.io/graphit-labs/graphit-scip".into(),
            version: "v1".into(),
            pull: "missing".into(),
            memory_bytes: 1 << 30,
            cpus: 1,
            pids: 64,
            tmpfs_bytes: 1 << 30,
            timeout: Duration::from_secs(60),
        };
        assert_eq!(settings.detect(None, &[]).await, None);
        let env = settings.docker_environment(&"/bin".into(), Path::new("/h"), None);
        assert!(env.contains(&("DOCKER_HOST".into(), "unix:///nonexistent.sock".into())));
        assert_eq!(
            settings
                .detect(Some(&PathBuf::from("/bin/false")), &env)
                .await,
            None
        );
        let job = settings.job_settings("rootless");
        assert!(job.contains(&("ast.scip.sandbox.runtime", json!("rootless"))));
        assert!(job.contains(&("ast.scip.enabled", json!(true))));
    }

    #[cfg(unix)]
    #[test]
    fn checkouts_are_opened_to_the_sandbox_user_without_following_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("src");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/f"), "x").unwrap();
        std::fs::write(root.join("run"), "x").unwrap();
        std::fs::set_permissions(root.join("a/f"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(root.join("a"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let outside = dir.path().join("outside");
        std::fs::write(&outside, "x").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        open_for_sandbox(&root).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root.join("a")), 0o705);
        assert_eq!(mode(&root.join("a/f")), 0o604);
        assert_eq!(mode(&root.join("run")), 0o705);
        assert_eq!(mode(&outside), 0o600);
    }
}
