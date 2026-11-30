use super::*;
use graphit_data::{
    knowledge_document_projection as h,
    knowledge_document_update::{
        KnowledgeDocumentAuthoredUpdate, KnowledgeDocumentReferenceUpdate,
    },
    knowledge_first_publication::publish_native_authored_with_reference_updates,
    knowledge_references::{
        KnowledgeAuthoredReference, KnowledgeReferenceScope, KnowledgeReferenceTargetKind,
    },
};

async fn task_with_references(server: &RoleToolServer, raw: &str) -> Value {
    let runtime = || Credential {
        role_binding: None,
        bearer: Zeroizing::new(raw.to_owned()),
        origin: Origin::Runtime,
    };
    let arguments = |input| serde_json::from_value::<Arguments>(json!({"input":input})).unwrap();
    let session = server.0.tasks.call(
        arguments(json!({"kind":"session","title":"Actual references","description":"Native source","strategy":"SDK"})),
        "save", true, runtime(), CancellationToken::new(),
    ).await.unwrap_or_else(|_| panic!("actual Task session publication failed"));
    let session_id = &session["id"];
    let task = server.0.tasks.call(
        arguments(json!({"kind":"task","session_id":session_id,"title":"Reference source","description":"Authored edges","task_type":"task","priority":1,
            "references":[{"target":{"type":"session","id":session_id},"relation":"supports"},
                {"target":{"type":"memory","id":"mem-foreign","scope":"user","scope_id":"other-owner"},"relation":"uses"}],
            "acceptance":["Read the actual source edges"]})),
        "save", true, runtime(), CancellationToken::new(),
    ).await.unwrap_or_else(|_| panic!("actual Task reference publication failed"));
    task["id"].clone()
}

pub(super) async fn knowledge_with_references(server: &RoleToolServer, raw: &str) {
    let cancellation = Cancellation::default();
    let original = request(&cancellation, server.0.task.content);
    let issuer = server.0.auth.issuer();
    let caller = issuer.authenticate_runtime(raw).unwrap();
    let snapshot = project_snapshot(server);
    let (paths, id, version) = &snapshot.projects[0];
    let project = PublicationScope::project(paths, *id).unwrap();

    let write = caller
        .with_project(ProjectSelection {
            scope: &project,
            version,
        })
        .unwrap();
    let fields: Vec<_> = ["alpha", "beta", "gamma"]
        .into_iter()
        .enumerate()
        .map(|(index, slug)| h::AuthoredPageFields {
            slug: Some(slug),
            title: Some(slug),
            body: Some("# Deployment policy\n\nOnly maintainers archive projects.\n"),
            kind: Some("page"),
            summary: Some("Deployment policy for maintainers."),
            description: None,
            summary_truncated: false,
            source_path: "docs/references.md",
            physical_digest: None,
            compilation_digest: h::CompilationDigest32::from_bytes(
                [u8::try_from(index + 1).unwrap(); 32],
            ),
            recipe: h::RecipeFields {
                id: h::AUTHORED_RECIPE_ID,
                parameters: Some(h::AuthoredParameters {
                    fallback_title: "fallback",
                    kind_on_absent: "page",
                    max_summary_bytes: n(256),
                }),
            },
            updated_at: None,
            stale_since: None,
            stale_after: None,
            resolved_wiki_targets: &[],
        })
        .collect();
    let prepared = h::prepare(
        original.snapshot(),
        &fields,
        &[],
        h::KnowledgeDocumentProjectionLimits {
            max_documents: n(128),
            max_observations: n(128),
            max_rows: n(1024),
            max_field_bytes: n(65536),
            max_text_bytes: n(4 * 1048576),
        },
    )
    .unwrap();
    let edges = [
        KnowledgeAuthoredReference {
            target_kind: KnowledgeReferenceTargetKind::Knowledge,
            scope: KnowledgeReferenceScope::Project(*id),
            id: "beta",
            context: None,
            relation: "supports",
            field: None,
        },
        KnowledgeAuthoredReference {
            target_kind: KnowledgeReferenceTargetKind::Memory,
            scope: KnowledgeReferenceScope::User("other-owner"),
            id: "mem-foreign",
            context: None,
            relation: "uses",
            field: None,
        },
    ];
    publish_native_authored_with_reference_updates(
        original.snapshot(),
        &write,
        &prepared,
        &[
            KnowledgeDocumentReferenceUpdate {
                slug: "alpha",
                authored: KnowledgeDocumentAuthoredUpdate::Replace(&edges),
            },
            KnowledgeDocumentReferenceUpdate {
                slug: "beta",
                authored: KnowledgeDocumentAuthoredUpdate::Replace(&[]),
            },
            KnowledgeDocumentReferenceUpdate {
                slug: "gamma",
                authored: KnowledgeDocumentAuthoredUpdate::Preserve,
            },
        ],
        KnowledgeIndexWriteLimits {
            content: server.0.policy.knowledge.content,
        },
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_task_references_native_pages_keep_foreign_targets_unresolved() {
    let (_temp, server, raw) = fixture();
    let (_run, reference, bearer) = credential(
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
    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|tool| tool.name == "graphit_references"));
    let absent = graphit_records::task_spec::TaskId::new(std::num::NonZeroU128::MIN);
    assert_eq!(
        call(
            &client,
            "graphit_references",
            json!({"id":absent,"kind":"task"}),
            false
        )
        .await,
        "no_corpus"
    );
    let id = task_with_references(&server, &raw).await;
    let value = call(
        &client,
        "graphit_references",
        json!({"id":id,"kind":"task"}),
        false,
    )
    .await;
    let page = &value["published"]["outgoing"];
    // The structural session edge and two authored edges.
    let edges = page["results"].as_array().unwrap();
    assert!(page["next_cursor"].is_null());
    assert_eq!(edges.len(), 3);
    assert_eq!(edges[0]["reference"]["relation"], "session");
    assert!(
        edges
            .iter()
            .any(|edge| edge["reference"]["relation"] == "supports")
    );
    let foreign = edges
        .iter()
        .find(|edge| edge["reference"]["id"] == "mem-foreign")
        .unwrap();
    assert_eq!(foreign["target_resolution"], "unresolved");
    assert_eq!(foreign["reference"]["scope"]["user"], "other-owner");
    let peer = project_snapshot(&server).projects[1].clone();
    assert_eq!(
        call(
            &client,
            "graphit_references",
            json!({"project":format!("{}@{}", peer.1, peer.2.version()),"id":id,"kind":"task"}),
            true
        )
        .await["error"]["code"],
        "authentication_or_permission_denied"
    );
    assert_eq!(
        call(
            &client,
            "graphit_references",
            json!({"id":"alpha","kind":"knowledge"}),
            true
        )
        .await["error"]["code"],
        "authentication_or_permission_denied"
    );
    client.cancel().await.unwrap();
    server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_knowledge_references_native_states_and_foreign_targets() {
    let (_temp, server, raw) = fixture();
    let (_run, reference, bearer) = credential(
        &server,
        &raw,
        Role::Scout,
        &[Permission::Read(Module::Knowledge)],
        Duration::from_secs(90),
    );
    let (uri, serving) = serve(&server).await;
    let client = connect(
        &uri,
        role_credential(&reference, &bearer, server.0.task.content),
    )
    .await;
    let alpha = json!({"id":"alpha","kind":"knowledge"});
    assert_eq!(
        call(&client, "graphit_references", alpha.clone(), false).await,
        "no_corpus"
    );
    knowledge_with_references(&server, &raw).await;
    let first = call(&client, "graphit_references", alpha, false).await;
    let page = &first["published"]["read"]["outgoing"];
    assert_eq!(page["total"], 2);
    let rows = page["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let foreign = rows
        .iter()
        .find(|row| row["target_observation"] == "unresolved")
        .unwrap();
    assert_eq!(
        foreign["payload"]["authored"]["target"]["namespace"]["scope"]["user"],
        "other-owner"
    );
    let empty = call(
        &client,
        "graphit_references",
        json!({"id":"beta","kind":"knowledge"}),
        false,
    )
    .await;
    assert_eq!(empty["published"]["read"]["outgoing"]["total"], 0);
    assert_eq!(empty["published"]["read"]["outgoing"]["complete"], true);
    // Incoming lists the pages that link to beta, not beta's own links.
    let backlinks = call(
        &client,
        "graphit_references",
        json!({"id":"beta","kind":"knowledge","direction":"incoming"}),
        false,
    )
    .await;
    let read = &backlinks["published"]["read"];
    assert!(read["outgoing"].is_null(), "{backlinks}");
    assert_eq!(read["incoming"]["total"], 1, "{backlinks}");
    assert_eq!(
        call(
            &client,
            "graphit_references",
            json!({"id":"absent","kind":"knowledge"}),
            true
        )
        .await["error"]["code"],
        "unknown_source"
    );
    assert_eq!(
        call(
            &client,
            "graphit_references",
            json!({"id":graphit_records::task_spec::TaskId::new(std::num::NonZeroU128::MIN),"kind":"task"}),
            true
        )
        .await["error"]["code"],
        "authentication_or_permission_denied"
    );
    client.cancel().await.unwrap();
    server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
}
