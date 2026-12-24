//! A signed-in Web user's own AI credentials, applied to the agent runs made for them: API keys,
//! subscription tokens and agent login files.
//!
//! The credentials live encrypted on the user's Broker; this server reads them for one run and
//! keeps them in memory only until it ends. When the configured agent can use one of them, the
//! run gets none of the server's AI credentials; when it can use none, the run is refused
//! instead of running on the server's. A login file an agent reads from disk is written to a
//! directory made for that run alone, in memory where the system has a place for it, and
//! deleted when the run ends; what the agent rewrote in it (a refreshed login) is saved back to
//! the Broker first.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use futures_util::future::BoxFuture;
use graphit_auth::{
    Principal,
    broker::{
        ai_keys::{AiKey, AiKeys, AiKeysError},
        project_access::BrokerProjectAccess,
    },
};
use graphit_hub::{
    NativeBinding,
    agents::{AI_PROVIDERS, CredentialKind, KeySupport, StoredLogin, Takes, server_credential},
    policy::RequestContext,
};
use secrecy::ExposeSecret;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fmt, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};
use zeroize::Zeroizing;

type Environment = Vec<(OsString, OsString)>;
/// Saves a login file the agent refreshed back to its owner's Broker.
type Store = Arc<dyn Fn(String, Zeroizing<String>) -> BoxFuture<'static, ()> + Send + Sync>;

/// The Web user a run is for, with the credentials they saved (none is fine: the run then uses
/// the server's credentials). Their runs are kept apart from everyone else's.
#[derive(Clone)]
pub(crate) struct Person {
    keys: Vec<AiKey>,
    /// Where agents that keep logins or sessions next to them store this person's;
    /// `None` when this service has no installation directory.
    data: Option<PathBuf>,
    store: Option<Store>,
    /// Held by each run that uses one of their login files: an agent that refreshes the file
    /// rotates its refresh token, so two runs with one copy would lock each other out.
    files: Arc<tokio::sync::Mutex<()>>,
}

/// The person saved credentials, and the configured agent takes none of them.
#[derive(Debug)]
pub(crate) struct Unusable {
    agent: &'static str,
    saved: Vec<String>,
}
impl Unusable {
    pub const CODE: &'static str = "ai_credential_unusable";
}
impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} cannot use your saved AI credentials ({}); save one it takes in AI keys, or \
             remove yours to use this server's",
            self.agent,
            self.saved.join(", ")
        )
    }
}
impl std::error::Error for Unusable {}
/// Whether `error` is [`Unusable`], and its message.
pub(crate) fn unusable(error: &io::Error) -> Option<String> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Unusable>())
        .map(ToString::to_string)
}

impl Person {
    fn new(mut keys: Vec<AiKey>, data: Option<PathBuf>, store: Option<Store>, owner: &str) -> Self {
        keys.sort_by(|a, b| a.provider.cmp(&b.provider));
        Self {
            keys,
            data,
            store,
            files: lock(owner),
        }
    }
    fn usable<'a>(
        &'a self,
        support: &'a KeySupport,
    ) -> impl Iterator<Item = (&'a AiKey, Takes)> + 'a {
        self.keys.iter().filter_map(|key| {
            support
                .takes(&key.provider, key.kind)
                .map(|takes| (key, takes))
        })
    }
    /// `binding` cannot use any credential this person saved, and they saved some.
    pub fn refused(&self, binding: NativeBinding) -> Option<Unusable> {
        let support = &binding.spec().driver.keys;
        if self.keys.is_empty() || self.usable(support).next().is_some() {
            return None;
        }
        Some(Unusable {
            agent: binding.spec().name,
            saved: self
                .keys
                .iter()
                .map(|key| format!("{} {}", provider_name(&key.provider), kind_name(key.kind)))
                .collect(),
        })
    }
    /// Identifies the credentials `binding` runs with; `None` when it runs with the server's.
    pub fn fingerprint(&self, binding: NativeBinding) -> Option<[u8; 32]> {
        let mut digest = Sha256::new();
        let mut any = false;
        for (key, _) in self.usable(&binding.spec().driver.keys) {
            any = true;
            for part in [
                key.provider.as_str(),
                key.kind.as_str(),
                key.key.expose_secret(),
            ] {
                digest.update((part.len() as u64).to_le_bytes());
                digest.update(part);
            }
        }
        any.then(|| digest.finalize().into())
    }
    /// The texts to keep out of what the agent prints: each secret, and each token inside a
    /// login file.
    pub fn secrets(&self) -> Vec<String> {
        let mut secrets = Vec::new();
        for key in &self.keys {
            let secret = key.key.expose_secret();
            secrets.push(secret.to_owned());
            if key.kind == CredentialKind::AuthFile
                && let Ok(value) = serde_json::from_str::<serde_json::Value>(secret)
            {
                tokens(&value, &mut secrets);
            }
        }
        secrets
    }
    /// Whether a run of `binding` reads one of this person's login files.
    pub fn uses_files(&self, binding: NativeBinding) -> bool {
        self.usable(&binding.spec().driver.keys)
            .any(|(_, takes)| matches!(takes, Takes::File { .. }))
    }
    /// Held while a run uses this person's login files (see [`Person::uses_files`]).
    pub async fn files(&self) -> tokio::sync::OwnedMutexGuard<()> {
        Arc::clone(&self.files).lock_owned().await
    }
    /// Replace the server's AI credentials in `environment` with this person's, when they saved
    /// some `binding` can use; [`Unusable`] when they saved only others. The returned files
    /// live until [`RunFiles::finish`] or until they are dropped.
    pub fn apply(
        &self,
        binding: NativeBinding,
        environment: &mut Environment,
    ) -> io::Result<Option<RunFiles>> {
        if let Some(refused) = self.refused(binding) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, refused));
        }
        let support = &binding.spec().driver.keys;
        if self.keys.is_empty() {
            return Ok(None);
        }
        environment.retain(|(name, _)| !name.to_str().is_some_and(server_credential));
        let mut set = |name: &str, value: OsString| {
            environment.retain(|(key, _)| key != OsStr::new(name));
            environment.push((name.into(), value));
        };
        for (name, value) in support.env {
            set(name, value.into());
        }
        let mut logins = serde_json::Map::new();
        let mut files: Option<RunFiles> = None;
        for (key, takes) in self.usable(support) {
            let secret = key.key.expose_secret();
            match takes {
                Takes::ProviderVariables => {
                    let variables = AI_PROVIDERS
                        .iter()
                        .find(|provider| provider.id == key.provider)
                        .map_or(&[][..], |provider| provider.variables);
                    for name in variables {
                        set(name, secret.into());
                    }
                }
                Takes::Variable(name) => set(name, secret.into()),
                Takes::File {
                    directory,
                    name,
                    keep,
                    config,
                } => {
                    let run = match &mut files {
                        Some(run) => run,
                        None => files.insert(RunFiles::new(self.store.clone())?),
                    };
                    let kept = self.data.as_ref().map(|data| data.join(binding.as_str()));
                    run.write(key, name, keep, kept.as_deref(), config)?;
                    set(directory, run.dir.path().into());
                }
            }
            if key.kind == CredentialKind::ApiKey {
                logins.insert(
                    key.provider.clone(),
                    serde_json::json!({"type": "api", "key": secret}),
                );
            }
        }
        match support.login {
            StoredLogin::Loses => {}
            StoredLogin::Directory(name) => {
                let data = self.data.as_ref().ok_or(io::ErrorKind::Unsupported)?;
                private_directory(data)?;
                set(name, data.into());
            }
            StoredLogin::Json(name) => {
                set(name, serde_json::Value::Object(logins).to_string().into());
            }
        }
        Ok(files)
    }
}

/// Every string in a login file long enough to be a token.
fn tokens(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) if text.len() >= 16 => out.push(text.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|item| tokens(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| tokens(item, out)),
        _ => {}
    }
}
fn provider_name(id: &str) -> &str {
    AI_PROVIDERS
        .iter()
        .find(|provider| provider.id == id)
        .map_or(id, |provider| provider.name)
}
fn kind_name(kind: CredentialKind) -> &'static str {
    match kind {
        CredentialKind::ApiKey => "API key",
        CredentialKind::SubscriptionToken => "subscription token",
        CredentialKind::AuthFile => "login file",
    }
}
/// One lock per person, shared by every [`Person`] made for them while any is alive.
fn lock(owner: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(owner).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(owner.to_owned(), Arc::downgrade(&lock));
    lock
}

/// The login files one run reads, in a directory of its own.
pub(crate) struct RunFiles {
    dir: tempfile::TempDir,
    written: Vec<(String, PathBuf, Zeroizing<String>)>,
    store: Option<Store>,
}
impl RunFiles {
    fn new(store: Option<Store>) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("run-");
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        Ok(Self {
            dir: builder.tempdir_in(credential_root()?)?,
            written: Vec::new(),
            store,
        })
    }
    fn write(
        &mut self,
        key: &AiKey,
        name: &str,
        keep: &[&str],
        kept: Option<&Path>,
        config: Option<(&str, &str)>,
    ) -> io::Result<()> {
        let secret = Zeroizing::new(key.key.expose_secret().to_owned());
        let path = self.dir.path().join(name);
        private_file(&path, secret.as_bytes())?;
        if let Some((file, text)) = config {
            private_file(&self.dir.path().join(file), text.as_bytes())?;
        }
        // Sessions outlive the run so a later turn can resume; without a link (Windows, or no
        // installation directory) they last as long as the run.
        #[cfg(unix)]
        if let Some(kept) = kept {
            for name in keep {
                let target = kept.join(name);
                private_directory(&target)?;
                std::os::unix::fs::symlink(&target, self.dir.path().join(name))?;
            }
        }
        #[cfg(not(unix))]
        let _ = (keep, kept);
        self.written.push((key.provider.clone(), path, secret));
        Ok(())
    }
    /// Save what the agent refreshed back to the Broker, then delete the run's directory.
    pub async fn finish(self) {
        for (provider, path, original) in &self.written {
            let Ok(now) = std::fs::read_to_string(path).map(Zeroizing::new) else {
                continue;
            };
            let changed = now.trim() != original.trim();
            let login = serde_json::from_str::<serde_json::Value>(&now)
                .is_ok_and(|value| value.is_object());
            if let (true, true, Some(store)) = (changed, login, &self.store) {
                store(provider.clone(), now).await;
            }
        }
        drop(self);
    }
}

/// The directory this process makes runs' login directories in: in memory where the system
/// has a place for it, readable by nobody (its entries can be opened only by name), and
/// emptied the first time this process uses it, so a stopped daemon leaves nothing behind.
fn credential_root() -> io::Result<PathBuf> {
    static ROOT: OnceLock<Result<PathBuf, io::ErrorKind>> = OnceLock::new();
    ROOT.get_or_init(|| prepare_root().map_err(|error| error.kind()))
        .clone()
        .map_err(io::Error::from)
}
fn prepare_root() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_dir())
        .or_else(|| {
            let shm = Path::new("/dev/shm");
            (cfg!(target_os = "linux") && shm.is_dir()).then(|| shm.to_owned())
        })
        .unwrap_or_else(std::env::temp_dir);
    #[cfg(unix)]
    let name = format!(
        "graphit-agent-credentials-{}",
        rustix::process::getuid().as_raw()
    );
    #[cfg(not(unix))]
    let name = "graphit-agent-credentials".to_owned();
    let root = base.join(name);
    match std::fs::symlink_metadata(&root) {
        Ok(metadata) => {
            // Someone else's directory, or a link, is never used.
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if !metadata.is_dir() || metadata.uid() != rustix::process::getuid().as_raw() {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                set_mode(&root, 0o700)?;
            }
            #[cfg(not(unix))]
            if !metadata.is_dir() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            std::fs::remove_dir_all(&root)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    #[cfg(unix)]
    let builder = {
        let mut builder = std::fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    builder.create(&root)?;
    #[cfg(unix)]
    set_mode(&root, 0o300)?;
    Ok(root)
}
#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}
fn private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(contents)
}
fn private_directory(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

impl crate::task_server::TaskServer {
    /// `user`'s saved credentials, read from their Broker for one run. A server not set up to
    /// keep them has none; any other failure stops the run, so nobody's work silently moves to
    /// the shared credentials.
    pub(crate) async fn person(
        &self,
        user: &Principal,
        backend: &Arc<BrokerProjectAccess>,
        original: &RequestContext<'_>,
    ) -> Result<Person, AiKeysError> {
        let keys = match (AiKeys {
            backend,
            issuer: self.issuer(),
            user,
        })
        .secrets(original)
        .await
        {
            Ok(keys) => keys,
            Err(error) if error.not_set_up() => {
                tracing::debug!(%error, "running without personal AI credentials");
                Vec::new()
            }
            Err(error) => {
                tracing::warn!(%error, "a person's AI credentials could not be read");
                return Err(error);
            }
        };
        let mut owner = Sha256::new();
        owner.update(user.provider().unwrap_or_default());
        owner.update([0]);
        owner.update(user.actor().identifier().to_string());
        let owner = hex(&owner.finalize());
        let data = self
            .live_configuration(None, original.snapshot())
            .and_then(|(installation, ..)| {
                installation.global_path(&["runtime", "agent-data", &owner])
            })
            .ok();
        let store = keys
            .iter()
            .any(|key| key.kind == CredentialKind::AuthFile)
            .then(|| self.login_store(user, backend));
        Ok(Person::new(keys, data, store, &owner))
    }
    /// Saves a refreshed login file back with the person's own token, as the AI keys page does.
    fn login_store(&self, user: &Principal, backend: &Arc<BrokerProjectAccess>) -> Store {
        let (tasks, user, backend) = (self.clone(), user.clone(), Arc::clone(backend));
        Arc::new(move |provider, secret| {
            let (tasks, user, backend) = (tasks.clone(), user.clone(), Arc::clone(&backend));
            Box::pin(async move {
                let (limits, timeout, _) = tasks.browser_policy();
                let cancellation = graphit_core::file_lock::Cancellation::default();
                let Some(original) = std::time::Instant::now()
                    .checked_add(timeout)
                    .and_then(|deadline| RequestContext::new(limits, &cancellation, deadline).ok())
                else {
                    return;
                };
                let keys = AiKeys {
                    backend: &backend,
                    issuer: tasks.issuer(),
                    user: &user,
                };
                if let Err(error) = keys
                    .save(&provider, CredentialKind::AuthFile, &secret, &original)
                    .await
                {
                    tracing::warn!(%error, provider, "a refreshed login could not be saved back");
                }
            })
        })
    }
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use CredentialKind::*;

    fn person(keys: &[(&str, CredentialKind, &str)], data: &Path) -> Person {
        let keys = keys.iter().map(|(provider, kind, key)| AiKey {
            provider: (*provider).into(),
            kind: *kind,
            key: (*key).to_owned().into(),
        });
        Person::new(keys.collect(), Some(data.join("person")), None, "test")
    }
    fn environment() -> Environment {
        [
            ("PATH", "/bin"),
            ("ANTHROPIC_API_KEY", "shared"),
            ("ANTHROPIC_BASE_URL", "https://gateway.test"),
            ("OPENAI_API_KEY", "shared"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "shared"),
            ("AWS_SECRET_ACCESS_KEY", "shared"),
            ("CODEX_HOME", "/server/.codex"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .to_vec()
    }
    fn applied(
        person: &Person,
        binding: NativeBinding,
    ) -> (std::collections::BTreeMap<String, String>, Option<RunFiles>) {
        let mut environment = environment();
        let files = person.apply(binding, &mut environment).unwrap();
        let map = environment
            .into_iter()
            .map(|(k, v)| (k.into_string().unwrap(), v.into_string().unwrap()))
            .collect();
        (map, files)
    }

    #[test]
    fn a_usable_key_replaces_every_server_credential() {
        let dir = tempfile::tempdir().unwrap();
        let person = person(
            &[
                ("anthropic", ApiKey, "mine"),
                ("openai", ApiKey, "mine-too"),
            ],
            dir.path(),
        );
        let (claude, files) = applied(&person, NativeBinding::Claude);
        assert!(files.is_none());
        assert_eq!(claude["ANTHROPIC_API_KEY"], "mine");
        assert_eq!(claude["PATH"], "/bin");
        assert_eq!(claude["ANTHROPIC_BASE_URL"], "https://gateway.test");
        assert_eq!(claude["CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST"], "1");
        assert_eq!(claude["CODEX_HOME"], "/server/.codex");
        // Claude cannot use the OpenAI key, so it gets neither that one nor the server's.
        assert_eq!(claude.len(), 5, "{claude:?}");

        let (opencode, _) = applied(&person, NativeBinding::OpenCode);
        assert_eq!(opencode["ANTHROPIC_API_KEY"], "mine");
        assert_eq!(opencode["OPENAI_API_KEY"], "mine-too");
        let data = PathBuf::from(&opencode["XDG_DATA_HOME"]);
        assert!(data.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(data.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        }

        let (kilo, _) = applied(&person, NativeBinding::Kilo);
        let logins: serde_json::Value = serde_json::from_str(&kilo["KILO_AUTH_CONTENT"]).unwrap();
        assert_eq!(logins["anthropic"]["key"], "mine");
    }

    #[test]
    fn a_subscription_token_goes_where_the_agent_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let token = "sk-ant-oat01-person-token";
        let person = person(&[("anthropic", SubscriptionToken, token)], dir.path());
        let (claude, _) = applied(&person, NativeBinding::Claude);
        assert_eq!(claude["CLAUDE_CODE_OAUTH_TOKEN"], token);
        // The server's API key would win over the token; it is gone.
        assert!(!claude.contains_key("ANTHROPIC_API_KEY"));
        assert!(!claude.contains_key("CLAUDE_CODE_USE_BEDROCK"));
        assert!(person.fingerprint(NativeBinding::Claude).is_some());

        let copilot = self::person(&[("github", SubscriptionToken, "github_pat_x")], dir.path());
        let (env, _) = applied(&copilot, NativeBinding::Copilot);
        assert_eq!(env["COPILOT_GITHUB_TOKEN"], "github_pat_x");
        let kiro = self::person(&[("kiro", SubscriptionToken, "ksk_x")], dir.path());
        let (env, _) = applied(&kiro, NativeBinding::KiroV3);
        assert_eq!(env["KIRO_API_KEY"], "ksk_x");
        // A login stored on the server would win over the key: Kiro's data is the person's.
        assert!(PathBuf::from(&env["XDG_DATA_HOME"]).ends_with("person"));
    }

    #[test]
    fn credentials_the_agent_cannot_use_refuse_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let person = person(
            &[("anthropic", SubscriptionToken, "sk-ant-oat01-x")],
            dir.path(),
        );
        let Err(error) = person.apply(NativeBinding::OpenCode, &mut environment()) else {
            panic!("the run went ahead");
        };
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let message = unusable(&error).unwrap();
        assert!(message.starts_with("OpenCode cannot use"), "{message}");
        assert!(
            message.contains("Anthropic subscription token"),
            "{message}"
        );
        assert!(person.refused(NativeBinding::Claude).is_none());
        assert_eq!(person.fingerprint(NativeBinding::OpenCode), None);
        // Nobody's credentials: the server's stay.
        let nobody = self::person(&[], dir.path());
        let (env, files) = applied(&nobody, NativeBinding::Claude);
        assert_eq!(env["ANTHROPIC_API_KEY"], "shared");
        assert!(files.is_none());
    }

    #[tokio::test]
    async fn a_login_file_lives_for_one_run_and_a_refresh_is_saved_back() {
        let dir = tempfile::tempdir().unwrap();
        let login = r#"{"auth_mode":"chatgpt","tokens":{"refresh_token":"rt-0123456789abcdef"}}"#;
        let saved = Arc::new(Mutex::new(Vec::new()));
        let store: Store = {
            let saved = Arc::clone(&saved);
            Arc::new(move |provider, secret: Zeroizing<String>| {
                saved.lock().unwrap().push((provider, secret.to_string()));
                Box::pin(async {})
            })
        };
        let keys = vec![AiKey {
            provider: "openai".into(),
            kind: AuthFile,
            key: login.to_owned().into(),
        }];
        let person = Person::new(keys, Some(dir.path().join("person")), Some(store), "codex");
        assert!(person.uses_files(NativeBinding::Codex));
        assert!(person.secrets().contains(&"rt-0123456789abcdef".to_owned()));
        let (env, files) = applied(&person, NativeBinding::Codex);
        let files = files.unwrap();
        let home = PathBuf::from(&env["CODEX_HOME"]);
        assert_ne!(home, Path::new("/server/.codex"));
        assert_eq!(
            std::fs::read_to_string(home.join("auth.json")).unwrap(),
            login
        );
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(config.contains("forced_login_method = \"chatgpt\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&home), 0o700);
            assert_eq!(mode(&home.join("auth.json")), 0o600);
            // Other runs cannot list the directories next to it.
            assert_eq!(mode(home.parent().unwrap()), 0o300);
            // Sessions stay with the person after the run.
            std::fs::write(home.join("sessions").join("turn.jsonl"), b"{}").unwrap();
        }
        // The agent refreshed the login: the new one goes back to the Broker.
        let refreshed = login.replace("rt-0123456789abcdef", "rt-fedcba9876543210");
        std::fs::write(home.join("auth.json"), &refreshed).unwrap();
        files.finish().await;
        assert!(!home.exists());
        assert_eq!(
            *saved.lock().unwrap(),
            vec![("openai".to_owned(), refreshed)]
        );
        #[cfg(unix)]
        assert!(
            dir.path()
                .join("person/codex/sessions/turn.jsonl")
                .is_file()
        );
        // An unchanged login is not saved again, and a dropped run cleans up too.
        let (env, files) = applied(&person, NativeBinding::Codex);
        let home = PathBuf::from(&env["CODEX_HOME"]);
        files.unwrap().finish().await;
        assert_eq!(saved.lock().unwrap().len(), 1);
        assert!(!home.exists());
        let (env, files) = applied(&person, NativeBinding::Codex);
        drop(files);
        assert!(!PathBuf::from(&env["CODEX_HOME"]).exists());
    }

    #[test]
    fn fingerprints_follow_the_credentials_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let of = |keys: &[(&str, CredentialKind, &str)]| {
            person(keys, dir.path()).fingerprint(NativeBinding::Claude)
        };
        let one = of(&[("anthropic", ApiKey, "a")]);
        assert!(one.is_some());
        assert_ne!(one, of(&[("anthropic", ApiKey, "b")]));
        assert_ne!(one, of(&[("anthropic", SubscriptionToken, "a")]));
        assert_eq!(
            one,
            of(&[("openai", ApiKey, "x"), ("anthropic", ApiKey, "a")])
        );
    }
}
