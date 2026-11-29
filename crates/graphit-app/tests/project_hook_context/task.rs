#![cfg(target_os = "linux")]
use super::*;
use graphit_app::project_hook_context::TaskContextSelection;
use graphit_records::{
    reference_projection::AuthoredReferencesField,
    task_store::{
        NativeTaskStore, NewSession, NewTask, RecordGet, TaskStoreReadLimits, TaskStoreWriteLimits,
    },
};

fn task_read_limits() -> TaskStoreReadLimits {
    TaskStoreReadLimits {
        batch_rows: NonZeroU32::new(1).unwrap(),
    }
}
fn task_write_limits() -> TaskStoreWriteLimits {
    TaskStoreWriteLimits {
        read: task_read_limits(),
        references: graphit_records::task_store::TaskReferencesInputLimits {
            max_entries: NonZeroUsize::new(128).unwrap(),
            max_text_bytes: NonZeroUsize::new(1048576).unwrap(),
        },
    }
}
fn selection() -> TaskContextSelection {
    serde_json::from_value(json!({"session_id":"00000000000000000000000001"})).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_context_preserves_real_admission_request_and_recipient_failures() {
    let cancel = Cancellation::default();
    let mut ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer(&ctx);
    let (bearer, _reference, _run) = f.issue(&issuer, &mut ctx);
    let grant = issuer.verify_role(bearer.expose_for_transport()).unwrap();
    let read = grant.clone();
    let settings = modules(&[Module::Hooks, Module::Task]);
    let values = data();
    let variables = vars(&values);
    let selected = selection();
    let selected_input = || {
        let mut input = input(&settings, &variables);
        input.task_context = Some(&selected);
        input
    };
    assert!(matches!(
        error(render_project_hook(&ctx, selected_input(), None, None).await),
        HookContextError::MissingTaskAdmission
    ));
    assert!(matches!(
        error(
            render_project_hook(
                &ctx,
                selected_input(),
                None,
                Some((&read, task_read_limits()))
            )
            .await
        ),
        HookContextError::MissingTaskSession
    ));
    let mut delegate = selected_input();
    delegate.audience = MandateAudience::Delegate;
    assert!(matches!(
        error(render_project_hook(&ctx, delegate, None, Some((&read, task_read_limits()))).await),
        HookContextError::TaskRecipientDenied
    ));
    let mut other_version = values.clone();
    other_version.insert("project_version".into(), "other".into());
    let other_variables = vars(&other_version);
    let mut mismatch = input(&settings, &other_variables);
    mismatch.task_context = Some(&selected);
    assert!(matches!(
        error(render_project_hook(&ctx, mismatch, None, Some((&read, task_read_limits()))).await),
        HookContextError::ProjectVersionMismatch
    ));
    for reserved in ["project_task_state", "project_task_json"] {
        let mut variables = vars(&values);
        variables.push(InstructionVariable {
            name: reserved,
            value: InstructionValue::Text("forged"),
        });
        let forbidden = selection();
        let mut selected = input(&settings, &variables);
        selected.task_context = Some(&forbidden);
        assert!(matches!(
            error(
                render_project_hook(&ctx, selected, None, Some((&read, task_read_limits()))).await
            ),
            HookContextError::ReservedVariable
        ));
    }
    cancel.cancel();
    assert!(matches!(
        error(render_project_hook(&ctx, selected_input(), None, Some((&read, task_read_limits()))).await),
        HookContextError::Request(e) if e.kind() == std::io::ErrorKind::Interrupted
    ));
    let timeout_cancel = Cancellation::default();
    let expired = request_until(&timeout_cancel, Instant::now() + Duration::from_millis(1));
    tokio::time::sleep(Duration::from_millis(2)).await;
    assert!(matches!(
        error(render_project_hook(&expired, selected_input(), None, Some((&read, task_read_limits()))).await),
        HookContextError::Request(e) if e.kind() == std::io::ErrorKind::TimedOut
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selected_task_escaped_json_over_cap_is_causal_and_readonly() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer(&ctx);
    let write = f.owner(&issuer);
    let read = write.clone();
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        NewSession {
            title: "Bounded full intent".into(),
            description: "Keep the whole session.".into(),
            strategy: "Fail instead of truncating.".into(),
        },
        AuthoredReferencesField::Omitted,
        task_write_limits(),
    )
    .await
    .unwrap();
    let task = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        NewTask {
            commit: None,
            session_id: session.id,
            parent_id: None,
            depends_on: vec![],
            title: "Complete escaped task".into(),
            description: "α\n\"\\".repeat(2048),
            task_type: "task".into(),
            priority: 1,
            schedule: None,
            acceptance: vec!["Return the whole context or fail.".into()],
        },
        AuthoredReferencesField::Omitted,
        task_write_limits(),
    )
    .await
    .unwrap();
    let before = NativeTaskStore::read_record(
        ctx.snapshot(),
        &read,
        RecordGet {
            id: task.specification.id.into(),
            history: false,
            comments: false,
        },
        task_read_limits(),
    )
    .await
    .unwrap()
    .unwrap();
    let selected = TaskContextSelection {
        session_id: session.id,
        task_ids: vec![task.specification.id],
    };
    let memory_read = write.clone();
    let memory_write = write.clone();
    NativeMemoryStore::create(
        ctx.snapshot(),
        &memory_write,
        memory("paired-memory", true),
        write_limits(),
    )
    .await
    .unwrap();
    let settings = modules(&[Module::Hooks, Module::Memory, Module::Task]);
    let mut values = data();
    values.remove("skill_name_task");
    let variables = vars(&values);
    let mut limited = input(&settings, &variables);
    limited.task_context = Some(&selected);
    limited.instruction_limits.max_variable_bytes = NonZeroUsize::new(4096).unwrap();
    let cause = error(
        render_project_hook(
            &ctx,
            limited,
            Some((&memory_read, read_limits())),
            Some((&read, task_read_limits())),
        )
        .await,
    );
    assert!(matches!(cause, HookContextError::Instruction(ref e)
        if e.kind() == InstructionErrorKind::LimitExceeded(graphit_runtime::instructions::InstructionLimit::VariableBytes)));
    assert!(cause.source().is_some());
    assert!(!format!("{cause:?}").contains("Complete escaped task"));
    assert_eq!(
        NativeTaskStore::read_record(
            ctx.snapshot(),
            &read,
            RecordGet {
                id: task.specification.id.into(),
                history: false,
                comments: false,
            },
            task_read_limits(),
        )
        .await
        .unwrap()
        .unwrap(),
        before
    );
    let complete_values = data();
    let complete_variables = vars(&complete_values);
    let mut complete = input(&settings, &complete_variables);
    complete.task_context = Some(&selected);
    let paired = render_project_hook(
        &ctx,
        complete,
        Some((&memory_read, read_limits())),
        Some((&read, task_read_limits())),
    )
    .await
    .unwrap();
    assert!(body(&paired).contains("PROJECT Task state: loaded."));
    assert!(body(&paired).contains("PROJECT Memory state: loaded."));
    assert!(body(&paired).contains("PROJECT paired-memory"));
    assert_eq!(
        NativeTaskStore::read_record(
            ctx.snapshot(),
            &read,
            RecordGet {
                id: task.specification.id.into(),
                history: false,
                comments: false,
            },
            task_read_limits(),
        )
        .await
        .unwrap()
        .unwrap(),
        before
    );
}
