//! The worker's clone cache: one bare, full clone per repository, a lock per repository and
//! least-recently-used eviction under a size and count limit.
//!
//! ```text
//! work_dir/cache/<repo_id>.git   bare clone shared by the worker's jobs
//! work_dir/cache/<repo_id>.lock  held for every fetch or checkout
//! work_dir/jobs/<job_id>/        a job's checkout and state (removed after it)
//! ```
use super::{
    git::{GitError, GitSettings},
    wire::Marker,
};
use graphit_core::file_lock::Cancellation;
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs::File,
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

#[derive(Clone, Debug)]
pub struct CacheLimits {
    pub max_bytes: u64,
    pub max_repositories: usize,
    pub fetch_timeout: Duration,
    pub max_fetch_bytes: u64,
}

/// Local git operations are short; network ones use `fetch_timeout`.
const LOCAL: Duration = Duration::from_secs(120);
/// How often the fetch watchdog measures the clone.
const WATCH_INTERVAL: Duration = Duration::from_secs(2);

pub struct Cache {
    root: PathBuf,
    limits: CacheLimits,
    git: GitSettings,
}

/// Holds one repository's lock; dropped, the lock is released.
pub struct Locked<'a> {
    cache: &'a Cache,
    repo: String,
    _file: File,
}

fn git_error(error: io::Error) -> GitError {
    GitError {
        code: "cache_failed",
        message: error.to_string(),
    }
}
fn valid_repo_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Cache {
    pub fn new(work_dir: &Path, limits: CacheLimits, git: GitSettings) -> io::Result<Self> {
        let root = work_dir.join("cache");
        std::fs::create_dir_all(&root)?;
        Ok(Self { root, limits, git })
    }
    pub fn git(&self) -> &GitSettings {
        &self.git
    }
    fn dir(&self, repo: &str) -> PathBuf {
        self.root.join(format!("{repo}.git"))
    }

    /// Takes the repository's lock, waiting for another job of this worker to release it.
    pub async fn lock(&self, repo: &str) -> Result<Locked<'_>, GitError> {
        if !valid_repo_id(repo) {
            return Err(GitError {
                code: "invalid_repository",
                message: "invalid repository id".into(),
            });
        }
        let path = self.root.join(format!("{repo}.lock"));
        let file = tokio::task::spawn_blocking(move || -> io::Result<File> {
            let file = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)?;
            file.lock()?;
            // The lock file's time is the repository's last use.
            file.set_modified(SystemTime::now())?;
            Ok(file)
        })
        .await
        .map_err(|e| git_error(io::Error::other(e)))?
        .map_err(git_error)?;
        Ok(Locked {
            cache: self,
            repo: repo.to_owned(),
            _file: file,
        })
    }

    /// Removes least-recently-used repositories that no job holds until the cache is within
    /// its count and size limits.
    pub fn evict(&self, keep: &str) -> io::Result<Vec<String>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(repo) = name.strip_suffix(".git") else {
                continue;
            };
            let lock = self.root.join(format!("{repo}.lock"));
            let used = std::fs::metadata(&lock)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            entries.push((used, repo.to_owned(), disk_usage(&entry.path())?));
        }
        entries.sort();
        let mut total: u64 = entries.iter().map(|(_, _, size)| size).sum();
        let mut count = entries.len();
        let mut evicted = Vec::new();
        for (_, repo, size) in entries {
            if count <= self.limits.max_repositories && total <= self.limits.max_bytes {
                break;
            }
            if repo == keep {
                continue;
            }
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.root.join(format!("{repo}.lock")))?;
            if lock.try_lock().is_err() {
                continue;
            }
            std::fs::remove_dir_all(self.dir(&repo))?;
            total = total.saturating_sub(size);
            count -= 1;
            evicted.push(repo);
        }
        Ok(evicted)
    }
}

/// Bytes used by every file under `path`.
pub fn disk_usage(path: &Path) -> io::Result<u64> {
    let mut total = 0;
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                total += entry.metadata()?.len();
            }
        }
    }
    Ok(total)
}

/// Measures `dir` every `interval` until it grows by more than `limit` over `before`, then
/// cancels `stop` and returns `true`. `outer` cancelling also cancels `stop`. Runs until
/// aborted otherwise.
async fn watch_growth(
    dir: PathBuf,
    before: u64,
    limit: u64,
    interval: Duration,
    stop: Cancellation,
    outer: Cancellation,
) -> bool {
    loop {
        tokio::select! {
            () = outer.cancelled() => {
                stop.cancel();
                return false;
            }
            () = tokio::time::sleep(interval) => {}
        }
        let measured = dir.clone();
        let used = tokio::task::spawn_blocking(move || disk_usage(&measured))
            .await
            .ok()
            .and_then(Result::ok);
        if used.is_some_and(|used| used.saturating_sub(before) > limit) {
            stop.cancel();
            return true;
        }
    }
}

#[derive(Deserialize)]
struct MarkerDocument {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    ephemeral: bool,
}

/// The marker at `.graphit/project.json`, if it parses with a project ID.
pub fn parse_marker(bytes: &[u8]) -> Option<Marker> {
    let document: MarkerDocument = serde_json::from_slice(bytes).ok()?;
    let id = document.id.parse::<ulid::Ulid>().ok()?;
    Some(Marker {
        id: id.to_string(),
        name: document.name,
        ephemeral: document.ephemeral,
    })
}

impl Locked<'_> {
    fn dir(&self) -> PathBuf {
        self.cache.dir(&self.repo)
    }
    async fn git(
        &self,
        args: &[&OsStr],
        timeout: Duration,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, GitError> {
        let dir = self.dir();
        self.cache
            .git
            .run(&self.cache.root, Some(&dir), args, timeout, cancel)
            .await
    }
    fn os<'a>(args: &[&'a str]) -> Vec<&'a OsStr> {
        args.iter().map(|arg| OsStr::new(*arg)).collect()
    }

    /// Creates the bare clone if missing and points `origin` at `url`.
    pub async fn prepare(&self, url: &str, cancel: &Cancellation) -> Result<(), GitError> {
        let dir = self.dir();
        if !dir.join("HEAD").is_file() {
            let _ = std::fs::remove_dir_all(&dir);
            self.cache
                .git
                .run(
                    &self.cache.root,
                    None,
                    &[
                        OsStr::new("init"),
                        OsStr::new("--bare"),
                        OsStr::new("-q"),
                        dir.as_os_str(),
                    ],
                    LOCAL,
                    cancel,
                )
                .await?;
        }
        self.git(
            &Self::os(&["config", "remote.origin.url", url]),
            LOCAL,
            cancel,
        )
        .await?;
        Ok(())
    }

    /// The remote's default branch, from `ls-remote --symref origin HEAD`.
    pub async fn default_branch(&self, cancel: &Cancellation) -> Result<Option<String>, GitError> {
        let out = self
            .git(
                &Self::os(&["ls-remote", "--symref", "origin", "HEAD"]),
                self.cache.limits.fetch_timeout,
                cancel,
            )
            .await?;
        Ok(String::from_utf8_lossy(&out).lines().find_map(|line| {
            let rest = line.strip_prefix("ref: refs/heads/")?;
            Some(rest.split('\t').next()?.to_owned())
        }))
    }

    /// The remote's current head of `branch`, without fetching.
    pub async fn remote_head(
        &self,
        branch: &str,
        cancel: &Cancellation,
    ) -> Result<Option<String>, GitError> {
        let reference = format!("refs/heads/{branch}");
        let out = self
            .git(
                &Self::os(&["ls-remote", "origin", &reference]),
                self.cache.limits.fetch_timeout,
                cancel,
            )
            .await?;
        Ok(String::from_utf8_lossy(&out).lines().find_map(|line| {
            let (sha, name) = line.split_once('\t')?;
            (name == reference).then(|| sha.to_owned())
        }))
    }

    /// Fetches every branch (`None`) or one, pruning deleted branches on a full fetch. A
    /// watchdog measures the clone while git runs and stops a fetch that grows it by more than
    /// `max_fetch_bytes`; the size is checked again once git ends.
    pub async fn fetch(&self, branch: Option<&str>, cancel: &Cancellation) -> Result<(), GitError> {
        let dir = self.dir();
        let before = disk_usage(&dir).map_err(git_error)?;
        let refspec = match branch {
            Some(branch) => format!("+refs/heads/{branch}:refs/heads/{branch}"),
            None => "+refs/heads/*:refs/heads/*".to_owned(),
        };
        let mut args = vec!["fetch", "-q", "--no-tags", "--no-write-fetch-head"];
        if branch.is_none() {
            args.push("--prune");
        }
        args.extend(["origin", &refspec]);
        let limit = self.cache.limits.max_fetch_bytes;
        let stop = Cancellation::default();
        let watchdog = tokio::spawn(watch_growth(
            dir.clone(),
            before,
            limit,
            WATCH_INTERVAL,
            stop.clone(),
            cancel.clone(),
        ));
        let fetched = self
            .git(&Self::os(&args), self.cache.limits.fetch_timeout, &stop)
            .await;
        watchdog.abort();
        let grew = watchdog.await.unwrap_or(false);
        let after = disk_usage(&dir).map_err(git_error)?;
        if grew || after.saturating_sub(before) > limit {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(GitError {
                code: "fetch_too_large",
                message: format!(
                    "the fetch grew the clone by more than {limit} bytes and was stopped"
                ),
            });
        }
        fetched?;
        let _ = self
            .git(&Self::os(&["gc", "--auto", "--quiet"]), LOCAL, cancel)
            .await;
        Ok(())
    }

    /// Every local branch and its commit.
    pub async fn heads(&self, cancel: &Cancellation) -> Result<Vec<(String, String)>, GitError> {
        let out = self
            .git(
                &Self::os(&[
                    "for-each-ref",
                    "--format=%(objectname) %(refname:strip=2)",
                    "refs/heads",
                ]),
                LOCAL,
                cancel,
            )
            .await?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| {
                let (sha, name) = line.split_once(' ')?;
                Some((name.to_owned(), sha.to_owned()))
            })
            .collect())
    }

    /// The marker in `commit`, if the commit has a parseable one.
    pub async fn marker(
        &self,
        commit: &str,
        cancel: &Cancellation,
    ) -> Result<Option<Marker>, GitError> {
        let object = format!("{commit}:.graphit/project.json");
        match self
            .git(&Self::os(&["cat-file", "blob", &object]), LOCAL, cancel)
            .await
        {
            Ok(bytes) if bytes.len() <= 1024 * 1024 => Ok(parse_marker(&bytes)),
            Ok(_) => Ok(None),
            Err(error) if error.code == "git_failed" || error.code == "repository_not_found" => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// A checkout of `commit` at `path` with `branch` checked out, so the daemon reads the
    /// branch as the project version. It is a clone sharing the cache's objects (no copy),
    /// independent of the cache's refs, so fetches never collide with a running job.
    pub async fn checkout(
        &self,
        path: &Path,
        branch: &str,
        commit: &str,
        cancel: &Cancellation,
    ) -> Result<(), GitError> {
        let git = &self.cache.git;
        let dir = self.dir();
        // The cache is the worker's own: the file transport is allowed for this clone only.
        git.run(
            &self.cache.root,
            None,
            &[
                OsStr::new("-c"),
                OsStr::new("protocol.file.allow=always"),
                OsStr::new("clone"),
                OsStr::new("-q"),
                OsStr::new("--shared"),
                OsStr::new("--no-checkout"),
                OsStr::new("--no-tags"),
                OsStr::new("--"),
                dir.as_os_str(),
                path.as_os_str(),
            ],
            LOCAL,
            cancel,
        )
        .await?;
        let branch_arg = format!("refs/heads/{branch}");
        git.run(
            path,
            None,
            &[OsStr::new("check-ref-format"), OsStr::new(&branch_arg)],
            LOCAL,
            cancel,
        )
        .await?;
        git.run(
            path,
            None,
            &[
                OsStr::new("checkout"),
                OsStr::new("-q"),
                OsStr::new("-B"),
                OsStr::new(branch),
                OsStr::new(commit),
                OsStr::new("--"),
            ],
            LOCAL,
            cancel,
        )
        .await?;
        Ok(())
    }
    /// Deletes this repository's clone, after corruption.
    pub fn discard(&self) {
        let _ = std::fs::remove_dir_all(self.dir());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_need_a_project_id_and_default_to_persistent() {
        let marker = parse_marker(
            br#"{"id":"01J9ZQ6M3V8Y5G2K7T4R1N0P9A","name":"demo","settings":{"x":1}}"#,
        )
        .unwrap();
        assert_eq!(marker.id, "01J9ZQ6M3V8Y5G2K7T4R1N0P9A");
        assert!(!marker.ephemeral);
        assert!(
            parse_marker(br#"{"id":"01J9ZQ6M3V8Y5G2K7T4R1N0P9A","ephemeral":true}"#)
                .unwrap()
                .ephemeral
        );
        assert!(parse_marker(br#"{"name":"demo"}"#).is_none());
        assert!(parse_marker(br#"{"id":"nope"}"#).is_none());
        assert!(parse_marker(b"not json").is_none());
    }

    #[tokio::test]
    async fn the_watchdog_stops_a_fetch_that_outgrows_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let stop = Cancellation::default();
        let watch = tokio::spawn(watch_growth(
            dir.path().to_owned(),
            0,
            1024,
            Duration::from_millis(20),
            stop.clone(),
            Cancellation::default(),
        ));
        // Growth within the limit is left alone.
        std::fs::write(dir.path().join("small"), vec![0u8; 512]).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!stop.is_cancelled());
        // A pack that outgrows it stops the fetch.
        std::fs::write(dir.path().join("tmp_pack"), vec![0u8; 4096]).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(5), watch)
                .await
                .unwrap()
                .unwrap()
        );
        assert!(stop.is_cancelled());
        // Cancelling the job cancels the fetch too, without counting as growth.
        let outer = Cancellation::default();
        let stop = Cancellation::default();
        let watch = tokio::spawn(watch_growth(
            dir.path().to_owned(),
            u64::MAX / 2,
            1,
            Duration::from_secs(60),
            stop.clone(),
            outer.clone(),
        ));
        outer.cancel();
        assert!(!watch.await.unwrap());
        assert!(stop.is_cancelled());
    }

    #[test]
    fn eviction_drops_the_least_recently_used_unlocked_clones() {
        let dir = tempfile::tempdir().unwrap();
        let git = GitSettings {
            git: "git".into(),
            home: dir.path().into(),
            path: "/usr/bin".into(),
            ssh_auth_sock: None,
            key_file: None,
            known_hosts_file: dir.path().join("known_hosts"),
            config_file: None,
            connect_timeout: Duration::from_secs(1),
        };
        let limits = CacheLimits {
            max_bytes: u64::MAX,
            max_repositories: 2,
            fetch_timeout: Duration::from_secs(1),
            max_fetch_bytes: u64::MAX,
        };
        let cache = Cache::new(dir.path(), limits, git).unwrap();
        for (i, repo) in ["a", "b", "c"].iter().enumerate() {
            std::fs::create_dir_all(cache.dir(repo)).unwrap();
            std::fs::write(cache.dir(repo).join("HEAD"), "x").unwrap();
            let lock = File::create(cache.root.join(format!("{repo}.lock"))).unwrap();
            lock.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100 + i as u64))
                .unwrap();
        }
        // `a` is the oldest but held by a job: `b` goes instead.
        let held = File::options()
            .write(true)
            .open(cache.root.join("a.lock"))
            .unwrap();
        held.lock().unwrap();
        assert_eq!(cache.evict("c").unwrap(), ["b"]);
        assert!(cache.dir("a").exists() && cache.dir("c").exists());
        drop(held);
        assert!(cache.evict("c").unwrap().is_empty());
        assert_eq!(disk_usage(&cache.dir("a")).unwrap(), 1);
    }
}
