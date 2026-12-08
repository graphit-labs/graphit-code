#[path = "../task_store/fixture.rs"]
pub(super) mod fixture;
use fixture::*;
use graphit_auth::{AuthError, Permission};
use graphit_core::file_lock::Cancellation;
use graphit_records::{task_protocol::*, task_store::*};
use serde_json::{Value, json};

const MAX_QUERY: usize = 1 << 20;

macro_rules! setup {
    ($ctx:ident, $f:ident, $authority:ident, $grant:ident, $read:ident) => {
        let cancellation = Cancellation::default();
        let $ctx = request(&cancellation);
        let $f = Fixture::new(&$ctx, "main");
        let $authority = $f.issuer();
        let $grant = $f.principal(&$authority);
        let $read = $grant.clone();
    };
}
/// Run one write request as the fixture principal and return the JSON result.
macro_rules! write {
    ($value:expr, $ctx:ident, $authority:ident, $grant:ident) => {{
        let request: WriteRequest = serde_json::from_value($value).unwrap();
        execute_write(request, $ctx.snapshot(), &$grant, write_limits())
            .await
            .map(|response| serde_json::to_value(response).unwrap())
    }};
}
macro_rules! read {
    ($value:expr, $ctx:ident, $read:ident) => {{
        let request: ReadRequest = serde_json::from_value($value).unwrap();
        execute_read(
            request,
            $ctx.snapshot(),
            &$read,
            read_limits(),
            std::num::NonZeroUsize::new(MAX_QUERY).unwrap(),
        )
        .await
        .map(|response| serde_json::to_value(response).unwrap())
    }};
}
fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lean_wire_saves_notes_finds_and_gets() {
    setup!(ctx, f, authority, grant, read);
    assert_eq!(
        read!(json!({"operation":"session_heads"}), ctx, read).unwrap(),
        json!({"items":[]})
    );
    let session = write!(
        json!({"operation":"save","input":{"kind":"session","title":"Session","strategy":"Implement"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    assert_eq!(keys(&session), ["id", "status"]);
    assert_eq!(session["status"], "open");
    let sid = session["id"].clone();
    let first = write!(
        json!({"operation":"save","input":{
            "kind":"task","session_id":sid,"title":"Requested behavior",
            "schedule":{"start_date":"2024-02-29","end_date":"2024-03-01"},
            "acceptance":["Required behavior"]
        }}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let id = first["id"].clone();
    let second = write!(
        json!({"operation":"save","input":{"kind":"task","session_id":sid,"title":"Follow up","depends_on":[id]}}),
        ctx,
        authority,
        grant
    )
    .unwrap();

    let task = read!(json!({"operation":"get","input":{"id":id}}), ctx, read).unwrap();
    assert_eq!(task["kind"], "task");
    assert_eq!(task["task_type"], "task");
    assert_eq!(task["priority"], 2);
    assert_eq!(task["acceptance"], json!(["Required behavior"]));
    assert_eq!(task["schedule"]["start_date"], "2024-02-29");
    assert_eq!(task["ready"], true);
    for absent in [
        "history",
        "comments",
        "owner",
        "progress",
        "commit",
        "description",
    ] {
        assert!(task.get(absent).is_none(), "{absent}");
    }

    // Starting is a status save; a progress note and a comment are notes.
    let started = write!(
        json!({"operation":"save","input":{"id":id,"status":"in_progress"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    assert_eq!(started, json!({"id":id,"status":"in_progress"}));
    let noted = write!(
        json!({"operation":"note","input":{"id":id,"body":"Halfway","next_step":"Finish"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    assert_eq!(noted, json!({"id":id}));
    write!(
        json!({"operation":"note","input":{"id":id,"kind":"decision","body":"  literal\n"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    write!(
        json!({"operation":"save","input":{"id":id,"status":"completed","commit":"0123456789abcdef0123456789abcdef01234567"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let task = read!(
        json!({"operation":"get","input":{"id":id,"history":true,"comments":true}}),
        ctx,
        read
    )
    .unwrap();
    assert_eq!(task["status"], "completed");
    assert_eq!(task["progress"]["summary"], "Halfway");
    assert_eq!(task["progress"]["next_step"], "Finish");
    assert_eq!(task["comments"][0]["kind"], "decision");
    assert_eq!(task["comments"][0]["body"], "  literal\n");
    assert_eq!(
        task["history"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["created", "updated", "comment", "updated"]
    );
    assert!(
        task["history"][3]["fields_changed"]
            .as_array()
            .unwrap()
            .contains(&json!("commit"))
    );

    // Find: default task list, blocked filter, text search and sessions.
    let all = read!(json!({"operation":"find","input":{"limit":1}}), ctx, read).unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 1);
    assert_eq!(all["items"][0]["kind"], "task");
    let cursor = all["cursor"].as_str().unwrap().to_owned();
    let rest = read!(
        json!({"operation":"find","input":{"limit":1,"cursor":cursor}}),
        ctx,
        read
    )
    .unwrap();
    assert_eq!(rest["items"].as_array().unwrap().len(), 1);
    assert!(rest.get("cursor").is_none());
    let ready = read!(
        json!({"operation":"find","input":{"blocked":false,"status":"open"}}),
        ctx,
        read
    )
    .unwrap();
    assert_eq!(ready["items"][0]["id"], second["id"]);
    assert_eq!(ready["items"][0]["ready"], true);
    let found = read!(
        json!({"operation":"find","input":{"text":"behavior"}}),
        ctx,
        read
    )
    .unwrap();
    assert_eq!(found["items"][0]["id"], id);
    assert!(found["items"][0]["score"].as_f64().unwrap() > 0.0);
    assert!(
        read!(
            json!({"operation":"find","input":{"text":"behavior","mode":"semantic"}}),
            ctx,
            read
        )
        .is_err()
    );
    let sessions = read!(
        json!({"operation":"find","input":{"kind":"session","text":"sess"}}),
        ctx,
        read
    )
    .unwrap();
    assert_eq!(sessions["items"][0]["kind"], "session");
    assert_eq!(sessions["items"][0]["total_tasks"], 2);
    assert!(matches!(
        read!(
            json!({"operation":"find","input":{"cursor":"not-a-cursor"}}),
            ctx,
            read
        ),
        Err(TaskStoreError::InvalidCursor)
    ));

    // A session update needs no kind when a session-only field is present.
    let session_id = sid.clone();
    write!(
        json!({"operation":"save","input":{"id":session_id,"strategy":"Revised"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let session = read!(json!({"operation":"get","input":{"id":sid}}), ctx, read).unwrap();
    assert_eq!(session["kind"], "session");
    assert_eq!(session["strategy"], "Revised");
    assert_eq!(session["tasks"].as_array().unwrap().len(), 2);
    assert!(matches!(
        read!(
            json!({"operation":"get","input":{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV"}}),
            ctx,
            read
        ),
        Err(TaskStoreError::MissingTask)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_classes_and_invalid_saves_are_rejected() {
    setup!(ctx, f, authority, grant, read);
    let _ = read;
    assert!(matches!(
        write!(
            json!({"operation":"save","input":{"title":"No kind"}}),
            ctx,
            authority,
            grant
        ),
        Err(TaskStoreError::Invalid(_))
    ));
    assert!(!f.project.runtime_root().join("task").exists());
    let session = write!(
        json!({"operation":"save","input":{"kind":"session","title":"S"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    for invalid in [
        json!({"kind":"task","title":"Missing session"}),
        json!({"kind":"task","session_id":session["id"],"title":"T","status":"completed"}),
        json!({"kind":"task","session_id":session["id"],"title":"T","priority":9}),
        json!({"kind":"task","session_id":session["id"],"title":"T","flagged":true}),
        json!({"kind":"session","title":"S","status":"in_progress"}),
        json!({"kind":"session","title":"S","acceptance":["x"]}),
        json!({"id":session["id"],"kind":"session","priority":1}),
    ] {
        assert!(
            write!(
                json!({"operation":"save","input":invalid}),
                ctx,
                authority,
                grant
            )
            .is_err()
        );
    }
    // Agents often restate the starting state; it is accepted.
    let open = write!(
        json!({"operation":"save","input":{"kind":"session","title":"Open","status":"open"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    assert_eq!(open["status"], "open");
    let open_task = write!(
        json!({"operation":"save","input":{
            "kind":"task","session_id":open["id"],"title":"T","status":"open","flagged":false
        }}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    assert_eq!(open_task["status"], "open");
    // A note is allowed with the narrow own-task permission; a save is not.
    let task = write!(
        json!({"operation":"save","input":{"kind":"task","session_id":session["id"],"title":"T"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let own = f.role(
        &authority,
        graphit_hub::native::Role::Scribe,
        &[Permission::WriteOwnTask],
    );
    let save: WriteRequest =
        serde_json::from_value(json!({"operation":"save","input":{"id":task["id"],"title":"X"}}))
            .unwrap();
    assert!(matches!(
        execute_write(save, ctx.snapshot(), &own, write_limits()).await,
        Err(TaskStoreError::Auth(AuthError::Denied))
    ));
    let note: WriteRequest =
        serde_json::from_value(json!({"operation":"note","input":{"id":task["id"],"body":"ok"}}))
            .unwrap();
    execute_write(note, ctx.snapshot(), &own, write_limits())
        .await
        .unwrap();
    let broad = &grant;
    let note: WriteRequest = serde_json::from_value(
        json!({"operation":"note","input":{"id":session["id"],"kind":"lesson","body":"no"}}),
    )
    .unwrap();
    assert!(matches!(
        execute_write(note, ctx.snapshot(), broad, write_limits()).await,
        Err(TaskStoreError::Invalid(_))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_wire_preserves_omission_clear_literal_tuples_and_rejects_invalid_before_birth()
{
    setup!(ctx, f, authority, grant, read);
    for refs in [
        Value::Null,
        json!({"wrong":"object"}),
        json!([{"target":{"type":"memory","id":"first"},"relation":"supports"},{"target":{"type":"memory","id":"last","context":"invalid"},"relation":"supports"}]),
        json!([{"target":{"type":"memory","id":"id"},"relation":"supports","field":null}]),
    ] {
        assert!(
            write!(
                json!({"operation":"save","input":{"kind":"session","title":"S","references":refs}}),
                ctx,
                authority,
                grant
            )
            .is_err()
        );
        assert!(!f.project.runtime_root().join("task").exists());
    }
    let session = write!(
        json!({"operation":"save","input":{"kind":"session","title":"S","references":[]}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let literal = json!([{"target":{"type":"memory","id":" literal\nid "},"relation":" rel\n ","field":" field "}]);
    let task = write!(
        json!({"operation":"save","input":{"kind":"task","session_id":session["id"],"title":"T","references":literal}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let id = task["id"].clone();
    write!(
        json!({"operation":"note","input":{"id":id,"body":"Keep"}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let kept = read!(json!({"operation":"get","input":{"id":id}}), ctx, read).unwrap();
    assert_eq!(kept["references"][0]["id"], " literal\nid ");
    write!(
        json!({"operation":"save","input":{"id":id,"references":[]}}),
        ctx,
        authority,
        grant
    )
    .unwrap();
    let cleared = read!(
        json!({"operation":"get","input":{"id":id,"history":true}}),
        ctx,
        read
    )
    .unwrap();
    assert_eq!(cleared["references"], json!([]));
    assert_eq!(
        cleared["history"].as_array().unwrap().last().unwrap()["fields_changed"],
        json!(["references"])
    );
}
