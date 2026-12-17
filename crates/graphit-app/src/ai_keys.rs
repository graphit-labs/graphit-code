//! A signed-in Web user's own AI keys, applied to the agent runs made for them.
//!
//! The keys live encrypted on the user's Broker; this server reads them for one run and keeps
//! them in memory only until it ends. When the configured agent can use one of them, the run
//! gets none of the server's AI credentials.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use graphit_auth::{
    Principal,
    broker::{
        ai_keys::{AiKey, AiKeys, AiKeysError},
        project_access::BrokerProjectAccess,
    },
};
use graphit_hub::{
    NativeBinding,
    agents::{AI_PROVIDERS, KeySupport, StoredLogin, server_credential},
    policy::RequestContext,
};
use secrecy::ExposeSecret;
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::PathBuf,
};

type Environment = Vec<(OsString, OsString)>;

/// The Web user a run is for, with the keys they saved (none is fine: the run then uses the
/// server's credentials). Their runs are kept apart from everyone else's.
#[derive(Clone)]
pub(crate) struct Person {
    keys: Vec<AiKey>,
    /// Where agents that keep logins next to their sessions store this person's sessions;
    /// `None` when this service has no installation directory.
    data: Option<PathBuf>,
}
impl Person {
    fn new(mut keys: Vec<AiKey>, data: Option<PathBuf>) -> Self {
        keys.sort_by(|a, b| a.provider.cmp(&b.provider));
        Self { keys, data }
    }
    fn usable<'a>(&'a self, support: &'a KeySupport) -> impl Iterator<Item = &'a AiKey> {
        self.keys
            .iter()
            .filter(|key| support.providers.contains(&key.provider.as_str()))
    }
    /// Identifies the keys `binding` runs with; `None` when it runs with the server's.
    pub fn fingerprint(&self, binding: NativeBinding) -> Option<[u8; 32]> {
        let mut digest = Sha256::new();
        let mut any = false;
        for key in self.usable(&binding.spec().driver.keys) {
            any = true;
            for part in [key.provider.as_str(), key.key.expose_secret()] {
                digest.update((part.len() as u64).to_le_bytes());
                digest.update(part);
            }
        }
        any.then(|| digest.finalize().into())
    }
    /// The key texts, to keep out of what the agent prints.
    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().map(|key| key.key.expose_secret())
    }
    /// Replace the server's AI credentials in `environment` with this person's, when they have
    /// a key `binding` can use.
    pub fn apply(&self, binding: NativeBinding, environment: &mut Environment) -> io::Result<()> {
        let support = &binding.spec().driver.keys;
        if self.usable(support).next().is_none() {
            return Ok(());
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
        for key in self.usable(support) {
            let secret = key.key.expose_secret();
            let variables = AI_PROVIDERS
                .iter()
                .find(|provider| provider.id == key.provider)
                .map_or(&[][..], |provider| provider.variables);
            for name in variables {
                set(name, secret.into());
            }
            logins.insert(
                key.provider.clone(),
                serde_json::json!({"type": "api", "key": secret}),
            );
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
        Ok(())
    }
}

fn private_directory(path: &std::path::Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

impl crate::task_server::TaskServer {
    /// `user`'s saved keys, read from their Broker for one run. A server not set up to keep
    /// keys has none; any other failure stops the run, so nobody's work silently moves to the
    /// shared credentials.
    pub(crate) async fn person(
        &self,
        user: &Principal,
        backend: &BrokerProjectAccess,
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
                tracing::debug!(%error, "running without personal AI keys");
                Vec::new()
            }
            Err(error) => {
                tracing::warn!(%error, "a person's AI keys could not be read");
                return Err(error);
            }
        };
        let mut owner = Sha256::new();
        owner.update(user.provider().unwrap_or_default());
        owner.update([0]);
        owner.update(user.actor().identifier().to_string());
        let data = self
            .live_configuration(None, original.snapshot())
            .and_then(|(installation, ..)| {
                installation.global_path(&["runtime", "agent-data", &hex(&owner.finalize())])
            })
            .ok();
        Ok(Person::new(keys, data))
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

    fn person(keys: &[(&str, &str)], data: &std::path::Path) -> Person {
        let keys = keys.iter().map(|(provider, key)| AiKey {
            provider: (*provider).into(),
            key: (*key).to_owned().into(),
        });
        Person::new(keys.collect(), Some(data.join("person")))
    }
    fn applied(
        person: &Person,
        binding: NativeBinding,
    ) -> std::collections::BTreeMap<String, String> {
        let mut environment: Environment = [
            ("PATH", "/bin"),
            ("ANTHROPIC_API_KEY", "shared"),
            ("ANTHROPIC_BASE_URL", "https://gateway.test"),
            ("OPENAI_API_KEY", "shared"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("AWS_SECRET_ACCESS_KEY", "shared"),
        ]
        .map(|(name, value)| (name.into(), value.into()))
        .to_vec();
        person.apply(binding, &mut environment).unwrap();
        environment
            .into_iter()
            .map(|(k, v)| (k.into_string().unwrap(), v.into_string().unwrap()))
            .collect()
    }

    #[test]
    fn a_usable_key_replaces_every_server_credential() {
        let dir = tempfile::tempdir().unwrap();
        let person = person(&[("anthropic", "mine"), ("openai", "mine-too")], dir.path());
        let claude = applied(&person, NativeBinding::Claude);
        assert_eq!(claude["ANTHROPIC_API_KEY"], "mine");
        assert_eq!(claude["PATH"], "/bin");
        assert_eq!(claude["ANTHROPIC_BASE_URL"], "https://gateway.test");
        assert_eq!(claude["CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST"], "1");
        // Claude cannot use the OpenAI key, so it gets neither that one nor the server's.
        assert_eq!(claude.len(), 4, "{claude:?}");

        let opencode = applied(&person, NativeBinding::OpenCode);
        assert_eq!(opencode["ANTHROPIC_API_KEY"], "mine");
        assert_eq!(opencode["OPENAI_API_KEY"], "mine-too");
        let data = PathBuf::from(&opencode["XDG_DATA_HOME"]);
        assert!(data.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(data.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        }

        let kilo = applied(&person, NativeBinding::Kilo);
        let logins: serde_json::Value = serde_json::from_str(&kilo["KILO_AUTH_CONTENT"]).unwrap();
        assert_eq!(logins["anthropic"]["key"], "mine");
    }

    #[test]
    fn a_key_the_agent_cannot_use_leaves_the_server_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let person = person(&[("openai", "mine")], dir.path());
        let claude = applied(&person, NativeBinding::Claude);
        assert_eq!(claude["ANTHROPIC_API_KEY"], "shared");
        assert_eq!(claude.len(), 6);
        assert_eq!(person.fingerprint(NativeBinding::Claude), None);
        let codex = applied(&person, NativeBinding::Codex);
        assert_eq!(codex["CODEX_API_KEY"], "mine");
        assert!(!codex.contains_key("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn fingerprints_follow_the_keys_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let of =
            |keys: &[(&str, &str)]| person(keys, dir.path()).fingerprint(NativeBinding::Claude);
        let one = of(&[("anthropic", "a")]);
        assert!(one.is_some());
        assert_ne!(one, of(&[("anthropic", "b")]));
        assert_eq!(one, of(&[("openai", "x"), ("anthropic", "a")]));
    }
}
