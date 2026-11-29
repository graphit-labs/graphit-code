use super::*;
use graphit_auth::{
    AuthError,
    broker::{
        BrokerRequestContext,
        oauth::{OAuthLimits, web::WebOAuth},
    },
};
use graphit_core::file_lock::Cancellation;
use std::{
    num::NonZeroUsize,
    time::{Duration, Instant},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_create_and_reopen_use_actual_user_schema_default_pin_and_original_attempt() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx).await;
    incoming!(f, ctx, read, write);
    assert_eq!(
        NativeUserMemoryStore::observe_heads(ctx.snapshot(), &read, head_limits())
            .await
            .unwrap(),
        UserMemoryHeadRead::NoCorpus
    );
    assert_eq!(
        NativeUserMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Ensure,
            write_limits()
        )
        .await
        .unwrap(),
        UserMemoryLexicalIndexOutcome::NoCorpus
    );
    assert!(!f.user.runtime_root().exists());
    let (a, b) = tokio::join!(
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("same '\nβ"), write_limits()),
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("same '\nβ"), write_limits())
    );
    // Without idempotency keys, two creates are two records.
    let a = a.unwrap();
    assert_ne!(a.id, b.unwrap().id);
    assert_eq!(a.revision, 1);
    assert_eq!(a.reference_generation, 1);
    assert_eq!(a.title, input("x").title);
    assert_eq!(a.tags, input("x").tags);
    let detail = NativeUserMemoryStore::get(ctx.snapshot(), &read, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.creation.input, input("same '\nβ"));
    assert_eq!(detail.creation.memory, a);
    assert_eq!(detail.generation.owner.identity.subject(), SUBJECT);
    assert_eq!(detail.generation.owner.identity.issuer(), f.server.origin);
    assert_eq!(detail.generation.physical_branch, None);
    assert_eq!(detail.generation.inherited_target, None);
    let uri = url::Url::from_file_path(f.user.runtime_root().join("memory/index.lance"))
        .unwrap()
        .to_string();
    let reopened =
        graphit_data::lance_branch_store::LanceBranchStore::open(&uri, user_memory_schema(), None)
            .await
            .unwrap();
    let pin = reopened.capture_target(None).await.unwrap();
    assert_eq!(pin.version(), detail.generation.sdk_version);
    assert_eq!(user_memory_schema().fields().len(), 25);
    let changed = NativeUserMemoryStore::update(
        ctx.snapshot(),
        &write,
        a.id,
        update("later", 1),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(changed.revision, 2);
    let after = NativeUserMemoryStore::get(ctx.snapshot(), &read, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.memory, changed);
    assert_eq!(
        after.generation.sdk_version,
        detail.generation.sdk_version + 1
    );
    let fresh_ctx = request(&cancel);
    let fresh_read = f.incoming(&fresh_ctx).await;
    assert_eq!(
        NativeUserMemoryStore::get(fresh_ctx.snapshot(), &fresh_read, a.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .memory,
        changed
    );
    assert_eq!(f.server.count("/userinfo"), 0);
    assert_eq!(f.server.count("/token"), 0);
}

#[tokio::test]
async fn missing_permissions_deny_without_birth() {
    for permissions in [
        vec![],
        vec![ALL[0]],
        vec![ALL[1]],
        vec![ALL[2]],
        vec![ALL[3]],
    ] {
        let cancel = Cancellation::default();
        let ctx = request(&cancel);
        let f = Fixture::with_permissions(&ctx, &permissions).await;
        let principal = f.incoming(&ctx).await;
        assert!(matches!(
            NativeUserMemoryStore::observe_heads(ctx.snapshot(), &principal, head_limits()).await,
            Err(MemoryStoreError::Auth(AuthError::Denied))
        ));
        assert!(matches!(
            NativeUserMemoryStore::create(
                ctx.snapshot(),
                &principal,
                input("denied"),
                write_limits()
            )
            .await,
            Err(MemoryStoreError::Auth(AuthError::Denied))
        ));
        assert!(!f.user.runtime_root().exists());
    }
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx).await;
    incoming!(f, ctx, read, write);
    let missing = "01KSH1CRFFG8Z74B5ZS78WW808".parse().unwrap();
    assert!(
        NativeUserMemoryStore::update(
            ctx.snapshot(),
            &write,
            missing,
            update("absent", 1),
            write_limits()
        )
        .await
        .is_err()
    );
    assert_eq!(
        NativeUserMemoryStore::history(ctx.snapshot(), &read, missing, read_limits())
            .await
            .unwrap(),
        None
    );
    assert!(!f.user.runtime_root().exists());
}

#[tokio::test]
async fn actual_incoming_cancel_and_deadline_invalidate_reads() {
    for ending in 1..3 {
        let cancel = Cancellation::default();
        let ctx = request(&cancel);
        let f = Fixture::new(&ctx).await;
        incoming!(f, ctx, read, write);
        let memory =
            NativeUserMemoryStore::create(ctx.snapshot(), &write, input("valid"), write_limits())
                .await
                .unwrap();
        match ending {
            1 => cancel.cancel(),
            2 => {
                let deadline = Instant::now() + Duration::from_millis(100);
                let timed = request_until(&cancel, deadline);
                tokio::time::sleep_until(deadline.into()).await;
                assert!(
                    NativeUserMemoryStore::get(timed.snapshot(), &read, memory.id, read_limits())
                        .await
                        .is_err()
                );
                continue;
            }
            _ => unreachable!(),
        }
        assert!(
            NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, read_limits())
                .await
                .is_err()
        );
        assert!(
            NativeUserMemoryStore::create(ctx.snapshot(), &write, input("late"), write_limits())
                .await
                .is_err()
        );
        assert_eq!(f.server.count("/userinfo"), 0);
        assert_eq!(f.server.count("/token"), 0);
    }
}

#[tokio::test]
async fn native_profile_admits_real_crud() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::native(&ctx).await;
    let read = f.native_principal(&ctx).await;
    let write = read.clone();
    let memory =
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("native"), write_limits())
            .await
            .unwrap();
    assert_eq!(
        NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .memory,
        memory
    );
    assert_eq!(f.server.count("/userinfo"), 0);
    assert_eq!(f.server.count("/token"), 0);
}

#[tokio::test]
async fn registered_web_reads_same_corpus_without_local_profile_or_userinfo() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx).await;
    incoming!(f, ctx, read, write);
    let memory =
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("web"), write_limits())
            .await
            .unwrap();
    let verifier_web = f.server.verifier(false, f.provider_revision());
    let flow = WebOAuth::new(
        &verifier_web,
        OAuthLimits {
            authorization_url_bytes: 8192,
            callback_bytes: 8192,
            callback_query_entries: 8,
            form_body_bytes: 8192,
            token_bytes: 8192,
            response_nodes: 32,
            response_scalar_bytes: 8192,
        },
        "https://workspace.example/callback",
        false,
    )
    .unwrap();
    let registered = flow
        .register(BrokerRequestContext::new(ctx.snapshot()))
        .await
        .unwrap();
    let raw=f.server.sign(&serde_json::json!({"iss":f.server.origin,"sub":SUBJECT,"aud":["broker-api",registered.resource()],"client_id":"web-client","jti":"web-records","token_use":"access","iat":now_seconds().saturating_sub(1),"exp":now_seconds()+600}));
    let web = flow
        .verify_access(&registered, &raw, BrokerRequestContext::new(ctx.snapshot()))
        .await
        .unwrap();
    let web_read = f
        .issuer
        .web_principal(web, &verifier_web, "service")
        .unwrap();
    assert_eq!(
        NativeUserMemoryStore::get(ctx.snapshot(), &web_read, memory.id, read_limits())
            .await
            .unwrap(),
        NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, read_limits())
            .await
            .unwrap()
    );
    assert_eq!(f.server.count("/register"), 1);
    assert_eq!(f.server.count("/userinfo"), 0);
    assert_eq!(f.server.count("/token"), 0);
}

#[tokio::test]
async fn foreign_subject_cannot_adopt_corpus() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx).await;
    incoming!(f, ctx, read, write);
    let memory =
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("isolation"), write_limits())
            .await
            .unwrap();
    // Another subject of the same issuer owns a different USER namespace.
    let verifier = f.server.verifier(true, f.provider_revision());
    let raw = f
        .server
        .token(&SUBJECT.to_uppercase(), RESOURCE, now_seconds() + 600);
    let identity = verifier
        .verify(&raw, BrokerRequestContext::new(ctx.snapshot()))
        .await
        .unwrap();
    let other = f
        .issuer
        .incoming_principal(identity, &verifier, "service")
        .unwrap();
    assert_ne!(other.user().unwrap(), read.user().unwrap());
    assert!(
        NativeUserMemoryStore::get(ctx.snapshot(), &other, memory.id, read_limits())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .memory,
        memory
    );
}

#[tokio::test]
async fn input_guard_and_complete_reads_preserve_no_birth_on_rejection() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx).await;
    incoming!(f, ctx, read, write);
    let mut limits = write_limits();
    limits.max_input_bytes = NonZeroUsize::new(1).unwrap();
    assert!(
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("too-large"), limits)
            .await
            .is_err()
    );
    assert!(!f.user.runtime_root().exists());
    let memory =
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("bounded"), write_limits())
            .await
            .unwrap();
    let mut query_only = read_limits();
    query_only.max_query_bytes = NonZeroUsize::MIN;
    assert!(
        NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, query_only)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        NativeUserMemoryStore::history(ctx.snapshot(), &read, memory.id, query_only)
            .await
            .is_ok()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn configured_user_directory_link_preserves_sdk_reads_and_writes() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx).await;
    incoming!(f, ctx, read, write);
    let memory =
        NativeUserMemoryStore::create(ctx.snapshot(), &write, input("linked-user"), write_limits())
            .await
            .unwrap();
    let root = f.user.user_root().unwrap();
    let relocated = root.with_extension("relocated");
    std::fs::rename(root, &relocated).unwrap();
    std::os::unix::fs::symlink(&relocated, root).unwrap();
    assert_eq!(
        NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .memory,
        memory
    );
    let changed = NativeUserMemoryStore::update(
        ctx.snapshot(),
        &write,
        memory.id,
        update("through-link", memory.revision),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(changed.revision, memory.revision + 1);
    assert_eq!(
        NativeUserMemoryStore::get(ctx.snapshot(), &read, memory.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .memory,
        changed
    );
}
