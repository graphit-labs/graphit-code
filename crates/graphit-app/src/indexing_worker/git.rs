//! Every git call a worker makes: the system `git` and OpenSSH with the worker's own key,
//! strict host keys, no prompts, no hooks, no filters and no local transports.
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How git and ssh run. Built once at worker start from `indexing.ssh.*`.
#[derive(Clone, Debug)]
pub struct GitSettings {
    pub git: PathBuf,
    pub home: PathBuf,
    /// The `PATH` children see, so `ssh` resolves as it does for the worker.
    pub path: OsString,
    pub ssh_auth_sock: Option<OsString>,
    /// Empty: OpenSSH's default identities and the user's ssh config.
    pub key_file: Option<PathBuf>,
    pub known_hosts_file: PathBuf,
    pub config_file: Option<PathBuf>,
    pub connect_timeout: Duration,
}

/// A failed git call, classified for the Broker.
#[derive(Debug)]
pub struct GitError {
    /// `host_key_unknown`, `host_key_changed`, `git_auth_failed`, `ssh_key_permissions`,
    /// `repository_not_found`, `git_timeout` or `git_failed`.
    pub code: &'static str,
    /// The redacted tail of git's stderr.
    pub message: String,
}
impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for GitError {}

fn quote(value: &OsStr) -> io::Result<String> {
    let text = value
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path is not UTF-8"))?;
    shlex::try_quote(text)
        .map(|q| q.into_owned())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path cannot be quoted"))
}

impl GitSettings {
    /// `GIT_SSH_COMMAND`. Command-line `-o` options win over any ssh config, so a user
    /// config cannot weaken host-key checking or batch mode.
    pub fn ssh_command(&self) -> io::Result<String> {
        let mut parts = vec![
            "ssh".to_owned(),
            "-o".into(),
            "BatchMode=yes".into(),
            "-o".into(),
            "StrictHostKeyChecking=yes".into(),
            "-o".into(),
            format!(
                "UserKnownHostsFile={}",
                quote(self.known_hosts_file.as_os_str())?
            ),
            "-o".into(),
            format!("ConnectTimeout={}", self.connect_timeout.as_secs().max(1)),
            "-o".into(),
            "ServerAliveInterval=15".into(),
            "-o".into(),
            "ServerAliveCountMax=4".into(),
        ];
        if let Some(config) = &self.config_file {
            parts.push("-F".into());
            parts.push(quote(config.as_os_str())?);
        }
        if let Some(key) = &self.key_file {
            parts.push("-i".into());
            parts.push(quote(key.as_os_str())?);
            parts.push("-o".into());
            parts.push("IdentitiesOnly=yes".into());
        }
        Ok(parts.join(" "))
    }

    /// The complete child environment: nothing is inherited.
    pub fn environment(&self) -> io::Result<Vec<(OsString, OsString)>> {
        let mut env: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), self.home.clone().into_os_string()),
            ("PATH".into(), self.path.clone()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_LFS_SKIP_SMUDGE".into(), "1".into()),
            ("GIT_ASKPASS".into(), "/bin/false".into()),
            ("SSH_ASKPASS".into(), "/bin/false".into()),
            ("LC_ALL".into(), "C".into()),
            ("GIT_SSH_COMMAND".into(), self.ssh_command()?.into()),
        ];
        if let Some(sock) = &self.ssh_auth_sock {
            env.push(("SSH_AUTH_SOCK".into(), sock.clone()));
        }
        Ok(env)
    }

    /// `git <hardening> [--git-dir DIR] <args>`: only the ssh transport, no hooks, no
    /// fsmonitor, no submodules.
    pub fn argv(&self, git_dir: Option<&Path>, args: &[&OsStr]) -> Vec<OsString> {
        let mut argv: Vec<OsString> = [
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.ssh.allow=always",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
            "-c",
            "fetch.recurseSubmodules=false",
            "-c",
            "gc.autoDetach=false",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        if let Some(dir) = git_dir {
            argv.push("--git-dir".into());
            argv.push(dir.as_os_str().to_owned());
        }
        argv.extend(args.iter().map(|a| a.to_os_string()));
        argv
    }

    /// Runs one git call and returns its stdout. Stdout and stderr are capped; the call is
    /// killed at `timeout` or on `cancel`.
    pub async fn run(
        &self,
        cwd: &Path,
        git_dir: Option<&Path>,
        args: &[&OsStr],
        timeout: Duration,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, GitError> {
        let request = graphit_process::Request {
            program: self.git.clone(),
            args: self.argv(git_dir, args),
            cwd: cwd.to_owned(),
            environment: self.environment().map_err(|e| GitError {
                code: "git_failed",
                message: e.to_string(),
            })?,
            stdin: None,
            limits: graphit_process::Limits {
                stdin_bytes: 0,
                stdout_bytes: 64 * 1024 * 1024,
                stderr_bytes: 4 * 1024 * 1024,
                termination_grace: Duration::from_secs(2),
                cleanup: Duration::from_secs(5),
            },
        };
        let original = SnapshotContext::new(Instant::now() + timeout, cancel.clone());
        let outcome = graphit_process::run(
            request,
            graphit_process::Retention::Full,
            &mut graphit_process::IgnoreChunks,
            &original,
        )
        .await;
        match outcome {
            Ok(outcome) if outcome.status.success() => Ok(outcome
                .transcript
                .map(|t| t.stdout().to_vec())
                .unwrap_or_default()),
            Ok(outcome) => {
                let stderr = outcome
                    .transcript
                    .as_ref()
                    .map(|t| String::from_utf8_lossy(t.stderr()).into_owned())
                    .unwrap_or_default();
                Err(GitError {
                    code: classify(&stderr),
                    message: redact(&stderr),
                })
            }
            Err(failure) => {
                let timed_out = matches!(failure.reason, graphit_process::Reason::TimedOut);
                Err(GitError {
                    code: if timed_out {
                        "git_timeout"
                    } else {
                        "git_failed"
                    },
                    message: format!("{:?}", failure.reason),
                })
            }
        }
    }
}

/// The Broker's error code for git's stderr.
pub fn classify(stderr: &str) -> &'static str {
    let text = stderr.to_ascii_lowercase();
    if text.contains("remote host identification has changed")
        || text.contains("host key for") && text.contains("has changed")
    {
        "host_key_changed"
    } else if text.contains("host key verification failed")
        || text.contains("no matching host key")
        || text.contains("no ") && text.contains("host key is known")
    {
        "host_key_unknown"
    } else if text.contains("unprotected private key file") || text.contains("bad permissions") {
        "ssh_key_permissions"
    } else if text.contains("permission denied (publickey")
        || text.contains("permission denied")
        || text.contains("could not read from remote repository") && text.contains("access rights")
    {
        "git_auth_failed"
    } else if text.contains("repository not found")
        || text.contains("does not appear to be a git repository")
        || text.contains("not found")
    {
        "repository_not_found"
    } else {
        "git_failed"
    }
}

/// The last 4 KiB of git output with user-info stripped from URLs.
pub fn redact(stderr: &str) -> String {
    let tail = if stderr.len() > 4096 {
        let mut start = stderr.len() - 4096;
        while !stderr.is_char_boundary(start) {
            start += 1;
        }
        &stderr[start..]
    } else {
        stderr
    };
    tail.split_whitespace()
        .map(|word| match word.split_once("://") {
            Some((scheme, rest)) if rest.contains('@') && rest.find('@') < rest.find('/') => {
                let (_, host) = rest.split_once('@').unwrap_or_default();
                format!("{scheme}://***@{host}")
            }
            _ => word.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Re-validates a lease's repository URL: the ssh or scp form only, no leading `-`, no
/// whitespace or control characters, and the host in `allowed_hosts` when that is set.
pub fn validate_url(url: &str, allowed_hosts: &[String]) -> Result<(), &'static str> {
    if url.is_empty()
        || url.len() > 512
        || url.starts_with('-')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("invalid_url");
    }
    let (authority, path) = if let Some(rest) = url.strip_prefix("ssh://") {
        rest.split_once('/').ok_or("invalid_url")?
    } else if url.contains("://") || url.starts_with("ext::") || url.starts_with('/') {
        return Err("invalid_url");
    } else {
        let (authority, path) = url.split_once(':').ok_or("invalid_url")?;
        if authority.contains('/') {
            return Err("invalid_url");
        }
        (authority, path)
    };
    let (user, host_port) = authority.split_once('@').ok_or("invalid_url")?;
    let host = if url.starts_with("ssh://") {
        host_port.rsplit_once(':').map_or(host_port, |(h, _)| h)
    } else {
        host_port
    };
    if user.is_empty()
        || user.starts_with('-')
        || user.contains(':')
        || host.is_empty()
        || host.starts_with('-')
        || path.trim_start_matches('/').is_empty()
        || path.trim_start_matches('/').starts_with('-')
    {
        return Err("invalid_url");
    }
    if !allowed_hosts.is_empty() && !allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return Err("invalid_url");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(key: Option<&str>, config: Option<&str>) -> GitSettings {
        GitSettings {
            git: "/usr/bin/git".into(),
            home: "/home/graphit".into(),
            path: "/usr/bin:/bin".into(),
            ssh_auth_sock: None,
            key_file: key.map(PathBuf::from),
            known_hosts_file: "/run/secrets/known hosts".into(),
            config_file: config.map(PathBuf::from),
            connect_timeout: Duration::from_secs(15),
        }
    }

    #[test]
    fn ssh_runs_strict_and_in_batch_mode_with_the_configured_key() {
        assert_eq!(
            settings(None, None).ssh_command().unwrap(),
            "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes \
             -o UserKnownHostsFile='/run/secrets/known hosts' -o ConnectTimeout=15 \
             -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
        );
        let keyed = settings(
            Some("/run/secrets/id_ed25519"),
            Some("/etc/graphit/ssh_config"),
        )
        .ssh_command()
        .unwrap();
        assert!(keyed.ends_with(
            " -F /etc/graphit/ssh_config -i /run/secrets/id_ed25519 -o IdentitiesOnly=yes"
        ));
    }

    #[test]
    fn git_gets_a_closed_environment_and_hardened_options() {
        let s = settings(None, None);
        let env = s.environment().unwrap();
        let get = |key: &str| {
            env.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.to_str().unwrap().to_owned())
        };
        assert_eq!(get("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
        assert_eq!(get("GIT_CONFIG_NOSYSTEM").as_deref(), Some("1"));
        assert_eq!(get("GIT_CONFIG_GLOBAL").as_deref(), Some("/dev/null"));
        assert_eq!(get("GIT_LFS_SKIP_SMUDGE").as_deref(), Some("1"));
        assert_eq!(get("HOME").as_deref(), Some("/home/graphit"));
        assert!(get("SSH_AUTH_SOCK").is_none());
        assert!(
            get("GIT_SSH_COMMAND")
                .unwrap()
                .starts_with("ssh -o BatchMode=yes")
        );
        let argv = s.argv(
            Some(Path::new("/cache/r.git")),
            &[OsStr::new("fetch"), OsStr::new("--"), OsStr::new("origin")],
        );
        let text: Vec<_> = argv.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            text,
            [
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.ssh.allow=always",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
                "-c",
                "fetch.recurseSubmodules=false",
                "-c",
                "gc.autoDetach=false",
                "--git-dir",
                "/cache/r.git",
                "fetch",
                "--",
                "origin"
            ]
        );
        let with_agent = GitSettings {
            ssh_auth_sock: Some("/tmp/agent.sock".into()),
            ..s
        };
        assert!(
            with_agent
                .environment()
                .unwrap()
                .iter()
                .any(|(k, v)| k == "SSH_AUTH_SOCK" && v == "/tmp/agent.sock")
        );
    }

    #[test]
    fn errors_are_classified_for_the_broker() {
        for (stderr, code) in [
            (
                "Host key verification failed.\nfatal: Could not read from remote repository.",
                "host_key_unknown",
            ),
            (
                "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!",
                "host_key_changed",
            ),
            (
                "git@github.com: Permission denied (publickey).",
                "git_auth_failed",
            ),
            (
                "WARNING: UNPROTECTED PRIVATE KEY FILE!\nPermissions 0644 for 'k' are too open.",
                "ssh_key_permissions",
            ),
            ("ERROR: Repository not found.", "repository_not_found"),
            ("fatal: something else", "git_failed"),
        ] {
            assert_eq!(classify(stderr), code, "{stderr}");
        }
        assert_eq!(
            redact("fatal: unable to access 'https://user:pw@host/repo'"),
            "fatal: unable to access 'https://***@host/repo'"
        );
    }

    #[test]
    fn lease_urls_are_validated_again() {
        let hosts = vec!["github.com".to_owned()];
        assert!(validate_url("git@github.com:org/repo.git", &hosts).is_ok());
        assert!(validate_url("ssh://git@github.com:22/org/repo.git", &hosts).is_ok());
        assert!(validate_url("git@other.example:org/repo.git", &[]).is_ok());
        for bad in [
            "git@gitlab.com:org/repo.git",
            "file:///srv/repo",
            "ext::sh",
            "/srv/repo",
            "-oProxyCommand=x",
            "git@github.com:-u",
            "https://github.com/org/repo",
            "git@github.com:org/re po",
        ] {
            assert!(validate_url(bad, &hosts).is_err(), "{bad}");
        }
    }
}
