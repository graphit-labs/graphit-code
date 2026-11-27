use graphit_auth::ProjectWriteOperation as Op;
use graphit_records::{task_protocol::*, task_spec::FieldUpdate};
use serde_json::json;

const ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

fn write(value: serde_json::Value) -> Result<WriteRequest, serde_json::Error> {
    serde_json::from_value(value)
}
fn read(value: serde_json::Value) -> Result<ReadRequest, serde_json::Error> {
    serde_json::from_value(value)
}

#[test]
fn only_five_operations_exist_and_removed_controls_are_rejected() {
    for operation in ["find", "get", "session_heads"] {
        let input = match operation {
            "get" => json!({"id":ID}),
            "find" => json!({}),
            _ => serde_json::Value::Null,
        };
        let value = if input.is_null() {
            json!({"operation":operation})
        } else {
            json!({"operation":operation,"input":input})
        };
        assert!(read(value).is_ok(), "{operation}");
    }
    for removed in [
        "get_task",
        "get_session",
        "catalogue",
        "search",
        "query",
        "schema",
        "read_view",
    ] {
        assert!(
            read(json!({"operation":removed,"input":{}})).is_err(),
            "{removed}"
        );
    }
    for removed in [
        "create_task",
        "claim_task",
        "heartbeat_task",
        "release_task",
        "verify_task_check",
        "complete_task",
        "cancel_session",
    ] {
        assert!(
            write(json!({"operation":removed,"input":{}})).is_err(),
            "{removed}"
        );
    }
    for field in [
        "idempotency_key",
        "lease_ms",
        "expected_revision",
        "reason",
        "claim",
        "checks",
    ] {
        let mut input = json!({"kind":"session","title":"S"});
        input[field] = json!("x");
        assert!(
            write(json!({"operation":"save","input":input})).is_err(),
            "{field}"
        );
    }
    assert!(write(json!({"operation":"note","input":{"id":ID,"body":"b","lease_ms":1}})).is_err());
    assert!(read(json!({"operation":"get","input":{"id":"not-a-ulid"}})).is_err());
    assert!(read(json!({"operation":"find","input":{"unknown":true}})).is_err());
}

#[test]
fn field_presence_distinguishes_keep_from_clear() {
    let WriteRequest::Save(absent) = write(json!({"operation":"save","input":{"id":ID}})).unwrap()
    else {
        panic!("save")
    };
    assert!(matches!(absent.commit, FieldUpdate::Keep));
    assert!(matches!(absent.schedule, FieldUpdate::Keep));
    assert!(matches!(absent.parent_id, FieldUpdate::Keep));
    let WriteRequest::Save(cleared) = write(
        json!({"operation":"save","input":{"id":ID,"commit":null,"schedule":null,"parent_id":null}}),
    )
    .unwrap() else {
        panic!("save")
    };
    assert!(matches!(cleared.commit, FieldUpdate::Set(None)));
    assert!(matches!(cleared.schedule, FieldUpdate::Set(None)));
    assert!(matches!(cleared.parent_id, FieldUpdate::Set(None)));
    let WriteRequest::Note(note) =
        write(json!({"operation":"note","input":{"id":ID,"body":"b"}})).unwrap()
    else {
        panic!("note")
    };
    assert_eq!(note.kind, graphit_records::task_store::NoteKind::Progress);
}

#[test]
fn classification_accepts_the_task_admission_family() {
    let save = write(json!({"operation":"save","input":{"id":ID}})).unwrap();
    let note = write(json!({"operation":"note","input":{"id":ID,"body":"b"}})).unwrap();
    assert_eq!(save.required_operation(), Op::Task);
    assert_eq!(note.required_operation(), Op::OwnTask);
    assert!(save.accepts(Op::Task) && save.accepts(Op::CoordinateTask));
    assert!(!save.accepts(Op::OwnTask) && !save.accepts(Op::Memory));
    assert!(
        note.accepts(Op::OwnTask) && note.accepts(Op::Task) && note.accepts(Op::CoordinateTask)
    );
    assert!(!note.accepts(Op::Memory));
}

#[test]
fn find_limits_default_cap_and_build_search_queries() {
    let ReadRequest::Find(find) = read(json!({"operation":"find","input":{}})).unwrap() else {
        panic!("find")
    };
    assert_eq!(find.limit().get(), DEFAULT_LIMIT);
    assert!(find.search_query().unwrap().is_none());
    let ReadRequest::Find(find) = read(
        json!({"operation":"find","input":{"text":"needle","limit":1000,"status":"open","mode":"hybrid"}}),
    )
    .unwrap() else {
        panic!("find")
    };
    assert_eq!(find.limit().get(), MAX_LIMIT);
    let query = find.search_query().unwrap().unwrap();
    assert_eq!(query.text, "needle");
    assert_eq!(query.page_size.get(), MAX_LIMIT);
    assert_eq!(query.top_k.get(), SEARCH_TOP_K);
    assert!(query.cursor.is_none());
    let ReadRequest::Find(sessions) =
        read(json!({"operation":"find","input":{"kind":"session","text":"x"}})).unwrap()
    else {
        panic!("find")
    };
    assert!(sessions.search_query().unwrap().is_none());
    let ReadRequest::Find(bad) =
        read(json!({"operation":"find","input":{"text":"x","cursor":"garbage"}})).unwrap()
    else {
        panic!("find")
    };
    assert!(bad.search_query().is_err());
}
