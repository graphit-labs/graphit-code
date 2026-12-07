use super::*;
use graphit_auth::Permission;
use graphit_core::{
    artifact_store::PublicationSlot, brand::Brand, file_lock::Cancellation,
    module_settings::Module, project_paths::InstallationPaths,
};
use graphit_hub::{NativeBinding, RemoteFileOrigin, SourceRef, registry::InstalledArtifact};
use std::{
    fs,
    time::{Duration, Instant},
};

fn fixture() -> crate::source_server::test_fixture::Fixture {
    crate::source_server::test_fixture::fixture(
        &[
            Permission::Read(Module::Ast),
            Permission::Read(Module::Knowledge),
        ],
        Brand::default(),
        NativeBinding::KiroV3,
    )
}

fn remote_entry(
    fixture: &crate::source_server::test_fixture::Fixture,
    kind: ArtifactType,
    digest: [u8; 32],
) -> InstalledArtifact {
    let registry = &fixture.server.policy().registry;
    let projection = registry.limits().projection();
    let source = SourceRef::hub_cache(
        &fixture.paths,
        fixture.projects[0].1,
        kind,
        ArtifactId::new("fixture/remote", projection).unwrap(),
        None,
        ConcreteVersion::new("v1", projection).unwrap(),
        projection,
    )
    .unwrap();
    InstalledArtifact {
        consumer: PublicationSlot::Scope,
        artifact_type: kind,
        id: source.id().clone(),
        installations: vec![Installation {
            target: InstallationTarget::GlobalNative,
            original_source: source,
            display: None,
            alias: None,
            entry_name: None,
            backend: InstalledBackend::RemoteNative(
                RemoteNativeRecord::new(
                    "selected",
                    "captured-native",
                    "us-east-1",
                    None,
                    "fixture",
                    digest,
                    projection,
                )
                .unwrap(),
            ),
            payload: InstalledPayload::Original,
            owners: graphit_hub::registry::Owners::direct(),
        }],
    }
}

fn cache_entry(fixture: &crate::source_server::test_fixture::Fixture) -> InstalledArtifact {
    let projection = fixture.server.policy().registry.limits().projection();
    let source = SourceRef::hub_cache(
        &fixture.paths,
        fixture.projects[0].1,
        ArtifactType::Skill,
        ArtifactId::new("fixture/skill", projection).unwrap(),
        None,
        ConcreteVersion::new("v1", projection).unwrap(),
        projection,
    )
    .unwrap()
    .with_remote_file_origin(
        RemoteFileOrigin::Broker {
            provider: "selected".into(),
        },
        Sha256::digest(b"cached skill metadata").into(),
        projection,
    )
    .unwrap();
    InstalledArtifact {
        consumer: PublicationSlot::Scope,
        artifact_type: ArtifactType::Skill,
        id: source.id().clone(),
        installations: vec![Installation {
            target: InstallationTarget::GlobalCache,
            original_source: source,
            display: None,
            alias: None,
            entry_name: None,
            backend: InstalledBackend::GlobalCache,
            payload: InstalledPayload::Original,
            owners: graphit_hub::registry::Owners::direct(),
        }],
    }
}

#[tokio::test]
async fn captured_registry_selection_preserves_logical_sources_and_cache_metadata() {
    let fixture = fixture();
    let StoreOwner::Installation { installation_id } = fixture.auth.installation().owner() else {
        panic!("installation scope expected")
    };
    let policy = fixture.server.policy();
    let logical_registry =
        HubRegistry::global(&fixture.paths, installation_id, policy.registry.limits()).unwrap();
    let registry = &logical_registry;
    assert_eq!(
        registry.path().parent().unwrap(),
        fixture.auth.installation().owner_root()
    );
    let cached = cache_entry(&fixture);
    let ast_entry = remote_entry(
        &fixture,
        ArtifactType::Ast,
        Sha256::digest(b"AST metadata").into(),
    );
    let knowledge_entry = remote_entry(
        &fixture,
        ArtifactType::Knowledge,
        Sha256::digest(b"Knowledge metadata").into(),
    );
    {
        let mut writer = registry
            .writer(Duration::from_secs(5), &Cancellation::default())
            .unwrap();
        for entry in [&cached, &ast_entry, &knowledge_entry] {
            writer.put_metadata(entry.clone()).unwrap();
        }
    }
    let before = fs::read(registry.path()).unwrap();
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let caller = fixture
        .auth
        .issuer()
        .authenticate_runtime(&fixture.raw)
        .unwrap();
    for (kind, entry) in [
        (ArtifactType::Ast, &ast_entry),
        (ArtifactType::Knowledge, &knowledge_entry),
    ] {
        let source = &entry.installations[0].original_source;
        let selection = Selection::capture(
            &caller,
            kind,
            &original,
            registry,
            source.id(),
            source.version(),
        )
        .unwrap()
        .unwrap();
        assert!(Arc::ptr_eq(
            selection.request().snapshot(),
            original.snapshot()
        ));
        assert_eq!(selection.source(), source);
        assert_eq!(
            selection.source().root().as_path(),
            registry.path().parent().unwrap()
        );
        selection.recheck().unwrap();
        let document = registry.load().unwrap();
        assert_eq!(
            document.get_version(
                ArtifactType::Skill,
                cached.id.as_str(),
                cached.installations[0].original_source.version()
            ),
            Some(&cached)
        );
        assert_eq!(fs::read(registry.path()).unwrap(), before);
    }
    let selection = Selection::capture(
        &caller,
        ArtifactType::Knowledge,
        &original,
        registry,
        knowledge_entry.installations[0].original_source.id(),
        knowledge_entry.installations[0].original_source.version(),
    )
    .unwrap()
    .unwrap();
    let replacement = remote_entry(
        &fixture,
        ArtifactType::Knowledge,
        Sha256::digest(b"replacement metadata").into(),
    );
    registry
        .writer(Duration::from_secs(5), &cancel)
        .unwrap()
        .put_metadata(replacement)
        .unwrap();
    assert!(matches!(
        selection.recheck(),
        Err(ErrorKind::SelectionChanged)
    ));
    fixture.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn captured_registry_selection_rejects_foreign_root_and_preserves_cancel_cause() {
    let fixture = fixture();
    let policy = fixture.server.policy();
    let registry = &policy.registry;
    let entry = remote_entry(
        &fixture,
        ArtifactType::Knowledge,
        Sha256::digest(b"Knowledge metadata").into(),
    );
    let cancel = Cancellation::default();
    registry
        .writer(Duration::from_secs(5), &cancel)
        .unwrap()
        .put_metadata(entry.clone())
        .unwrap();
    let before = fs::read(registry.path()).unwrap();
    let original = RequestContext::new(
        policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let caller = fixture
        .auth
        .issuer()
        .authenticate_runtime(&fixture.raw)
        .unwrap();
    let source = &entry.installations[0].original_source;
    let selection = Selection::capture(
        &caller,
        ArtifactType::Knowledge,
        &original,
        registry,
        source.id(),
        source.version(),
    )
    .unwrap()
    .unwrap();
    let foreign_root = fixture.temp.path().join("foreign-installation");
    fs::create_dir(&foreign_root).unwrap();
    let paths = InstallationPaths::resolve(
        fixture.paths.brand().clone(),
        fixture.paths.start_directory(),
        fixture.paths.home_directory(),
        Some(&foreign_root),
    )
    .unwrap();
    let StoreOwner::Installation { installation_id } = fixture.auth.installation().owner() else {
        panic!("installation owner")
    };
    let foreign = HubRegistry::global(&paths, installation_id, registry.limits()).unwrap();
    assert!(matches!(
        Selection::capture(
            &caller,
            ArtifactType::Knowledge,
            &original,
            &foreign,
            source.id(),
            source.version(),
        ),
        Err(ErrorKind::InvalidInstallation)
    ));
    cancel.cancel();
    assert!(
        matches!(selection.recheck(), Err(ErrorKind::Operation(error)) if error.kind() == io::ErrorKind::Interrupted)
    );
    assert_eq!(fs::read(registry.path()).unwrap(), before);
    fixture.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn published_selection_reads_without_a_registry_record() {
    let fixture = fixture();
    let policy = fixture.server.policy();
    let registry = &policy.registry;
    let projection = registry.limits().projection();
    let before = fs::read(registry.path()).ok();
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let caller = fixture
        .auth
        .issuer()
        .authenticate_runtime(&fixture.raw)
        .unwrap();
    let producer = fixture.projects[0].1;
    let id = ArtifactId::new("published/docs", projection).unwrap();
    let version = ConcreteVersion::new("2026.11.1", projection).unwrap();
    let source =
        published::published_source(registry, producer, ArtifactType::Knowledge, &id, &version)
            .unwrap();
    assert_eq!(source.root().as_path(), registry.path().parent().unwrap());
    assert_eq!(source.origin(), SourceOrigin::HubCache);
    let installed = |source: SourceRef, backend| Installation {
        target: InstallationTarget::GlobalNative,
        original_source: source,
        display: None,
        alias: None,
        entry_name: None,
        backend,
        payload: InstalledPayload::Original,
        owners: graphit_hub::registry::Owners::direct(),
    };
    let record = RemoteNativeRecord::new(
        "selected",
        "captured-native",
        "us-east-1",
        None,
        "fixture",
        Sha256::digest(b"published root").into(),
        projection,
    )
    .unwrap();
    let selection = Selection::published(
        &caller,
        &original,
        registry,
        installed(
            source.clone(),
            InstalledBackend::RemoteNative(record.clone()),
        ),
    )
    .unwrap();
    assert_eq!(selection.source(), &source);
    assert_eq!(selection.record(), &record);
    // Not installed: capture finds nothing, yet the published selection stays valid.
    assert!(
        Selection::capture(
            &caller,
            ArtifactType::Knowledge,
            &original,
            registry,
            &id,
            &version
        )
        .unwrap()
        .is_none()
    );
    selection.recheck().unwrap();
    assert_eq!(fs::read(registry.path()).ok(), before);
    // Only remote AST or Knowledge releases can be read this way.
    let skill = published::published_source(registry, producer, ArtifactType::Skill, &id, &version)
        .unwrap();
    assert!(matches!(
        Selection::published(
            &caller,
            &original,
            registry,
            installed(skill, InstalledBackend::RemoteNative(record.clone())),
        ),
        Err(ErrorKind::InvalidInstallation)
    ));
    assert!(matches!(
        Selection::published(
            &caller,
            &original,
            registry,
            installed(source, InstalledBackend::GlobalCache),
        ),
        Err(ErrorKind::InvalidInstallation)
    ));
    cancel.cancel();
    assert!(
        matches!(selection.recheck(), Err(ErrorKind::Operation(error)) if error.kind() == io::ErrorKind::Interrupted)
    );
    fixture.server.shutdown().await.unwrap();
}

#[test]
fn published_location_is_strict_data() {
    let producer = "01M8PTMSYF584ED3CWA6HPRMBD";
    let value: published::Published =
        serde_json::from_value(serde_json::json!({"provider": "company", "producer": producer}))
            .unwrap();
    assert!(value.is_valid(64));
    assert!(
        serde_json::from_value::<published::Published>(
            serde_json::json!({"provider": "company", "producer": producer, "bucket": "x"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<published::Published>(
            serde_json::json!({"provider": "company", "producer": "not-a-project"})
        )
        .is_err()
    );
    for provider in ["", " company", "com\npany", &"p".repeat(65)] {
        let value = published::Published {
            provider: provider.to_owned(),
            producer: producer.parse().unwrap(),
        };
        assert!(!value.is_valid(64), "{provider:?}");
    }
}
