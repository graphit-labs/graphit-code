use super::*;

use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, InstallationTarget, SourceRef,
    registry::{
        ArtifactDisplayMetadata, Installation, InstalledArtifact, InstalledBackend,
        InstalledPayload,
    },
};

fn project_registry(server: &RoleToolServer, index: usize) -> HubRegistry {
    let snapshot = project_snapshot(server);
    let paths = &snapshot.projects[index].0;
    let identity = ProjectIdentityStore::at(paths).load().unwrap().unwrap();
    HubRegistry::project(
        paths,
        &identity,
        server.0.policy.source.native_install.hub.hub(),
    )
    .unwrap()
}
fn put(
    registry: &HubRegistry,
    source: SourceRef,
    target: InstallationTarget,
    backend: InstalledBackend,
) {
    let cancellation = Cancellation::default();
    registry
        .writer(Duration::from_secs(5), &cancellation)
        .unwrap()
        .put_metadata(InstalledArtifact {
            consumer: graphit_core::artifact_store::PublicationSlot::Scope,
            artifact_type: source.artifact_type(),
            id: source.id().clone(),
            installations: vec![Installation {
                target,
                original_source: source,
                alias: None,
                entry_name: None,
                display: Some(
                    ArtifactDisplayMetadata::new(
                        "Installed SDK artifact",
                        Some("**Author metadata**"),
                        &["role".into()],
                        registry.limits(),
                    )
                    .unwrap(),
                ),
                backend,
                payload: InstalledPayload::Original,
                owners: graphit_hub::registry::Owners::direct(),
            }],
        })
        .unwrap();
}
fn local(server: &RoleToolServer, id: &str, version: &str) -> SourceRef {
    let snapshot = project_snapshot(server);
    let policy = &server.0.policy.source.native_install.hub;
    SourceRef::local_link(
        graphit_core::native_path::NativePath::new(
            snapshot.projects[0].0.root().join("unopened-payload"),
        )
        .unwrap(),
        snapshot.projects[0].1,
        ArtifactType::Mcp,
        ArtifactId::new(id, policy.projection()).unwrap(),
        ConcreteVersion::new(version, policy.projection()).unwrap(),
        policy.projection(),
    )
    .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_hub_installed_metadata_pages_scope_binding_and_safe_projection() {
    let (_temp, server, raw) = fixture();
    let registry = project_registry(&server, 0);
    put(
        &registry,
        local(&server, "alpha/mcp", "release-one"),
        InstallationTarget::for_artifact(NativeBinding::KiroV3, ArtifactType::Mcp),
        InstalledBackend::Native,
    );
    put(
        &registry,
        local(&server, "beta/mcp", "release-two"),
        InstallationTarget::for_artifact(NativeBinding::KiroV3, ArtifactType::Mcp),
        InstalledBackend::Native,
    );
    put(
        &registry,
        local(&server, "foreign/binding", "foreign-version"),
        InstallationTarget::for_artifact(NativeBinding::Codex, ArtifactType::Mcp),
        InstalledBackend::Native,
    );
    assert!(
        !project_snapshot(&server).projects[0]
            .0
            .root()
            .join("unopened-payload")
            .exists()
    );
    let (_run, reference, bearer) = credential(
        &server,
        &raw,
        Role::Scout,
        &[Permission::Read(Module::Hub)],
        Duration::from_secs(90),
    );
    let (_other_run, denied_ref, denied_bearer) = credential(
        &server,
        &raw,
        Role::Tracker,
        &[Permission::Read(Module::Task)],
        Duration::from_secs(90),
    );
    let (uri, serving) = serve(&server).await;
    let client = connect(
        &uri,
        role_credential(&reference, &bearer, server.0.task.content),
    )
    .await;
    let denied = connect(
        &uri,
        role_credential(&denied_ref, &denied_bearer, server.0.task.content),
    )
    .await;
    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "graphit_hub_search"));
    assert!(tools.iter().any(|t| t.name == "graphit_hub_read"));
    assert!(!tools.iter().any(|t| t.name == "graphit_hub_install"));
    assert!(
        !denied
            .list_all_tools()
            .await
            .unwrap()
            .iter()
            .any(|t| t.name == "graphit_hub_search")
    );
    call(&denied, "graphit_hub_search", json!({"limit":1}), true).await;
    let first = call(&client, "graphit_hub_search", json!({"limit":1}), false).await;
    assert_eq!(first["entries"][0]["id"], "alpha/mcp");
    assert_eq!(first["next_offset"], 1);
    let second = call(
        &client,
        "graphit_hub_search",
        json!({"limit":1,"cursor":"1"}),
        false,
    )
    .await;
    assert_eq!(second["entries"][0]["id"], "beta/mcp");
    assert!(second["next_offset"].is_null());
    let all = call(&client, "graphit_hub_search", json!({"limit":10}), false).await;
    for entry in all["entries"].as_array().unwrap() {
        let keys = entry.as_object().unwrap();
        for private in [
            "root",
            "directory",
            "backend",
            "payload",
            "sha256",
            "endpoint",
            "bucket",
            "prefix",
            "credentials",
        ] {
            assert!(!keys.contains_key(private));
        }
        assert_eq!(entry["display"]["description"], "**Author metadata**");
    }
    let selected = call(
        &client,
        "graphit_hub_read",
        json!({"type":"mcp","id":"alpha/mcp","version":"release-one"}),
        false,
    )
    .await;
    assert_eq!(selected["entries"].as_array().unwrap().len(), 1);
    assert_eq!(selected["entries"][0]["version"], "release-one");
    let absent = call(
        &client,
        "graphit_hub_read",
        json!({"type":"mcp","id":"alpha/mcp","version":"latest"}),
        false,
    )
    .await;
    assert_eq!(absent["kind"], "artifact_not_installed");
    for input in [json!({"scope":"user","limit":1}), json!({"limit":0})] {
        call(&client, "graphit_hub_search", input, true).await;
    }
    call(
        &client,
        "graphit_hub_read",
        json!({"type":"mcp","id":"alpha/mcp"}),
        true,
    )
    .await;
    for path in ["../outside", "/outside"] {
        assert_eq!(
            call(
                &client,
                "graphit_hub_read",
                json!({"type":"mcp","id":"alpha/mcp","version":"release-one","path":path}),
                true
            )
            .await["error"]["code"],
            "invalid_arguments"
        );
    }
    let content = json!({"type":"mcp","id":"alpha/mcp","version":"release-one","path":"MCP.md"});
    let unavailable = call(&client, "graphit_hub_read", content.clone(), true).await;
    assert_eq!(unavailable["error"]["code"], "artifact_file_absent");
    assert!(unavailable.get("content").is_none());
    call(&denied, "graphit_hub_read", content, true).await;
    call(
        &client,
        "graphit_hub_search",
        json!({"project":project_snapshot(&server).projects[1].0.root().to_str().unwrap(),"limit":1}),
        true,
    )
    .await;
    client.cancel().await.unwrap();
    denied.cancel().await.unwrap();
    server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_hub_local_content_reads_owned_resources_and_links_without_network() {
    let (_temp, server, raw) = fixture();
    assert!(server.0.hub_http.is_none());
    let snapshot = project_snapshot(&server);
    let (paths, producer, _) = &snapshot.projects[0];
    let policy = &server.0.policy.source.native_install.hub;
    let registry = project_registry(&server, 0);
    let resource = SourceRef::resources(
        paths,
        *producer,
        ArtifactType::Mcp,
        ArtifactId::new("local/resource", policy.projection()).unwrap(),
        ConcreteVersion::new("local-release", policy.projection()).unwrap(),
        policy.projection(),
    )
    .unwrap();
    std::fs::create_dir_all(resource.directory().as_path()).unwrap();
    std::fs::write(
        resource.directory().as_path().join("config.json"),
        "{\"name\":\"Owned local resource\"}\n",
    )
    .unwrap();
    let linked = paths.root().join("linked");
    std::fs::create_dir(&linked).unwrap();
    std::fs::write(linked.join("README.md"), "# Owned local link\n").unwrap();
    let link = SourceRef::local_link(
        graphit_core::native_path::NativePath::new(linked.clone()).unwrap(),
        *producer,
        ArtifactType::Mcp,
        ArtifactId::new("local/link", policy.projection()).unwrap(),
        ConcreteVersion::new("local-release", policy.projection()).unwrap(),
        policy.projection(),
    )
    .unwrap();
    let foreign = snapshot.projects[1].0.root().join("private");
    std::fs::create_dir(&foreign).unwrap();
    std::fs::write(foreign.join("SECRET.md"), [0xffu8, 0xfe]).unwrap();
    std::fs::write(
        foreign.join("README.md"),
        "Configured local source outside checkout\n",
    )
    .unwrap();
    let escaped = SourceRef::local_link(
        graphit_core::native_path::NativePath::new(foreign.clone()).unwrap(),
        *producer,
        ArtifactType::Mcp,
        ArtifactId::new("outside/project", policy.projection()).unwrap(),
        ConcreteVersion::new("local-release", policy.projection()).unwrap(),
        policy.projection(),
    )
    .unwrap();
    let foreign_producer = SourceRef::local_link(
        graphit_core::native_path::NativePath::new(foreign.clone()).unwrap(),
        snapshot.projects[1].1,
        ArtifactType::Mcp,
        ArtifactId::new("foreign/producer", policy.projection()).unwrap(),
        ConcreteVersion::new("local-release", policy.projection()).unwrap(),
        policy.projection(),
    )
    .unwrap();
    for source in [resource, link, escaped, foreign_producer] {
        put(
            &registry,
            source,
            InstallationTarget::for_artifact(NativeBinding::KiroV3, ArtifactType::Mcp),
            InstalledBackend::Native,
        );
    }
    let (_run, reference, bearer) = credential(
        &server,
        &raw,
        Role::Scout,
        &[Permission::Read(Module::Hub)],
        Duration::from_secs(90),
    );
    let (_denied_run, denied_reference, denied_bearer) = credential(
        &server,
        &raw,
        Role::Tracker,
        &[Permission::Read(Module::Task)],
        Duration::from_secs(90),
    );
    let (uri, serving) = serve(&server).await;
    let client = connect(
        &uri,
        role_credential(&reference, &bearer, server.0.task.content),
    )
    .await;
    let denied = connect(
        &uri,
        role_credential(&denied_reference, &denied_bearer, server.0.task.content),
    )
    .await;
    let input = |id, path| json!({"type":"mcp","id":id,"version":"local-release","path":path});
    let resource = call(
        &client,
        "graphit_hub_read",
        input("local/resource", "config.json"),
        false,
    )
    .await;
    assert_eq!(resource["content"]["path"], "config.json");
    assert_eq!(
        resource["content"]["content"],
        "{\"name\":\"Owned local resource\"}\n"
    );
    let linked_body = call(
        &client,
        "graphit_hub_read",
        input("local/link", "README.md"),
        false,
    )
    .await;
    assert_eq!(linked_body["content"]["content"], "# Owned local link\n");
    let nontext = call(
        &client,
        "graphit_hub_read",
        input("outside/project", "SECRET.md"),
        true,
    )
    .await;
    assert_eq!(nontext["error"]["code"], "hub_read_failed");
    assert!(nontext.get("content").is_none());
    assert_eq!(
        call(
            &client,
            "graphit_hub_read",
            input("outside/project", "README.md"),
            false,
        )
        .await["content"]["content"],
        "Configured local source outside checkout\n"
    );
    assert_eq!(
        call(
            &client,
            "graphit_hub_read",
            input("foreign/producer", "README.md"),
            true,
        )
        .await["error"]["code"],
        "authentication_or_permission_denied"
    );
    for path in [
        "",
        "../private/SECRET.md",
        "/outside",
        "nested/../../outside",
        "nested\\SECRET.md",
    ] {
        assert_eq!(
            call(&client, "graphit_hub_read", input("local/link", path), true).await["error"]["code"],
            "invalid_arguments"
        );
    }
    assert_eq!(
        call(
            &client,
            "graphit_hub_read",
            input("local/link", "missing.md"),
            true
        )
        .await["error"]["code"],
        "artifact_file_absent"
    );
    call(
        &denied,
        "graphit_hub_read",
        input("local/resource", "config.json"),
        true,
    )
    .await;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&foreign, linked.join("alias")).unwrap();
        assert_eq!(
            call(
                &client,
                "graphit_hub_read",
                input("local/link", "alias/README.md"),
                false,
            )
            .await["content"]["content"],
            "Configured local source outside checkout\n"
        );
        let rejected = call(
            &client,
            "graphit_hub_read",
            input("local/link", "alias/SECRET.md"),
            true,
        )
        .await;
        assert!(rejected.get("content").is_none());
    }
    client.cancel().await.unwrap();
    denied.cancel().await.unwrap();
    server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
}
