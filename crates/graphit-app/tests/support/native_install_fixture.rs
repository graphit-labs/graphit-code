//! Temporary installations, signed Broker and canonical native datasets for compiled journeys.
pub(crate) use crate::native_install_auth as auth;
use arrow_array::{ArrayRef, RecordBatch, StringArray};
use graphit_core::{
    artifact_store::{CapturedSourceReader, CopyPolicy, SourceReadLimits},
    file_lock::Cancellation,
    project_paths::InstallationPaths,
};
use graphit_hub::{
    native_package::{self, PackageKind},
    policy::{HubResourcePolicy, RequestContext},
    registry::HubRegistry,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub fn original(cancel: &Cancellation) -> RequestContext<'_> {
    let config =
        graphit_core::config::ConfigSnapshot::new(&graphit_core::brand::Brand::default(), [])
            .unwrap();
    RequestContext::new(
        HubResourcePolicy::resolve(&config).unwrap().content(),
        cancel,
        Instant::now() + Duration::from_secs(180),
    )
    .unwrap()
}
/// This process's view of the installation's auth.json, for writes after the owner left.
fn own_store(paths: &InstallationPaths) -> Arc<graphit_auth::store::AuthStore> {
    Arc::new(
        graphit_auth::store::AuthStore::new(
            paths.root(),
            graphit_auth::profile::ProfileLimits::default(),
        )
        .unwrap(),
    )
}
pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub paths: InstallationPaths,
    pub policy: HubResourcePolicy,
    pub registry: HubRegistry,
    store: Arc<graphit_auth::store::AuthStore>,
}
impl Fixture {
    pub fn with_owner(
        broker: &auth::Broker,
        ctx: &RequestContext<'_>,
    ) -> (
        Self,
        Arc<graphit_daemon::auth_startup::DaemonAuth>,
        graphit_core::config::ConfigSnapshot,
    ) {
        let f = auth::Fixture::new(ctx, true);
        f.profile(broker, auth::now() + 600, "broker-api", false, ctx);
        let auth::Fixture {
            temp,
            paths,
            auth,
            policy,
            config,
            registry,
        } = f;
        let store = own_store(&paths);
        (
            Self {
                temp,
                paths,
                policy,
                registry,
                store,
            },
            auth,
            config,
        )
    }
    pub fn new(broker: &auth::Broker, ctx: &RequestContext<'_>, local: bool) -> Self {
        let f = auth::Fixture::new(ctx, true);
        f.profile(broker, auth::now() + 600, "broker-api", local, ctx);
        let cleared = f
            .store()
            .mutate(|doc| doc.logout(Some("native"), 1))
            .unwrap();
        assert_eq!(cleared, graphit_auth::store::AuthPublicationEffect::Applied);
        assert_eq!(f.key(ctx).len(), 64);
        assert!(
            f.config
                .layer(graphit_core::config::ConfigSource::Distribution)
                .is_some()
        );
        f.remove(ctx);
        let auth::Fixture {
            temp,
            paths,
            auth,
            policy,
            config,
            registry,
        } = f;
        drop(auth);
        drop(config);
        let store = own_store(&paths);
        Self {
            temp,
            paths,
            policy,
            registry,
            store,
        }
    }
    pub fn activate(
        &self,
        broker: &auth::Broker,
        _ctx: &RequestContext<'_>,
        audience: &str,
        local: bool,
    ) {
        use graphit_auth::profile::{
            LocalCredentials, OidcTokens, ProfileCredentials, ProfileData, Secret,
        };
        let data = ProfileData {
            name: "native".into(),
            provider: "service".into(),
            username: "display-only".into(),
            organization: None,
            teams: vec![],
            credentials: if local {
                ProfileCredentials::Local(LocalCredentials {
                    anonymous: false,
                    mcp_key: Some(Secret::new("fixture-local-key".into())),
                    broker_key: None,
                    embedding_api_key: None,
                    rerank_api_key: None,
                    s3: None,
                })
            } else {
                ProfileCredentials::Broker {
                    issuer: broker.origin.clone(),
                    subject: "native-fixture-sub".into(),
                    s3_disabled: true,
                    tokens: OidcTokens {
                        access_token: Secret::new(broker.token(auth::now() + 600, audience).into()),
                        refresh_token: None,
                        id_token: Secret::new("historical-fixture-id-token".into()),
                        // Interactive Broker logins store microseconds.
                        expires_at: ((auth::now() + 600) * 1_000_000).try_into().unwrap(),
                    },
                }
            },
        };
        let published = self
            .store
            .mutate(|doc| {
                let updated = doc.profile("native").map_or(1, |p| p.updated_at() + 1);
                doc.replace_profile_data(data, updated)?;
                doc.activate("native")
            })
            .unwrap();
        assert_eq!(
            published,
            graphit_auth::store::AuthPublicationEffect::Applied
        );
    }
    pub async fn package(
        &self,
        name: &str,
        kind: PackageKind,
        wrong_schema: bool,
        ctx: &RequestContext<'_>,
    ) -> PathBuf {
        let path = self.temp.path().join(name);
        fs::create_dir(&path).unwrap();
        if kind == PackageKind::Ast {
            crate::native_install::ast_payload(&path, ctx);
            let schema = if wrong_schema {
                graphit_data::knowledge_index::physical_schema()
            } else {
                graphit_ast::indexed_source::source_schema()
            };
            let batch = if wrong_schema {
                RecordBatch::new_empty(Arc::clone(&schema))
            } else {
                let columns: Vec<ArrayRef> = vec![
                    Arc::new(StringArray::from(vec!["file.any"])),
                    Arc::new(StringArray::from(vec![format!(
                        "{name} compiled installed source\nsecond line"
                    )])),
                ];
                RecordBatch::try_new(Arc::clone(&schema), columns).unwrap()
            };
            let store = graphit_data::lance_module_store::LanceModuleStore::create(
                path.join("graph.icebug/source.lance").to_str().unwrap(),
                schema,
                vec![batch],
            )
            .await
            .unwrap();
            drop(store);
        } else {
            let schema = if wrong_schema {
                graphit_ast::indexed_source::source_schema()
            } else {
                graphit_data::knowledge_index::physical_schema()
            };
            let store = graphit_data::lance_module_store::LanceModuleStore::create(
                path.join("index.lance").to_str().unwrap(),
                Arc::clone(&schema),
                vec![RecordBatch::new_empty(schema)],
            )
            .await
            .unwrap();
            drop(store);
        }
        let snapshot = self
            .policy
            .snapshot_policy(CopyPolicy::FollowLinks, [])
            .unwrap();
        let source = CapturedSourceReader::capture(
            &path,
            graphit_fs::NodeKind::Directory,
            &snapshot,
            SourceReadLimits::new(65536, 4096, 536870912).unwrap(),
            Arc::clone(ctx.snapshot()),
        )
        .unwrap();
        let zip = self.temp.path().join(format!("{name}.zip"));
        native_package::export(&source, kind, &zip, ctx.snapshot()).unwrap();
        zip
    }
    pub fn command(&self, cwd: &Path) -> std::process::Command {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_graphit"));
        // The fixture Broker is plain HTTP on loopback.
        command.args(["--json", "-c", "broker.allow_loopback_http=true"]);
        command
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.temp.path())
            .env("RUST_BACKTRACE", "0")
            .arg("--global-dir")
            .arg(self.paths.root());
        command
    }
}
