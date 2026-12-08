//! Signed Web users keep their own Answers and share them into a project the Broker admits.
use super::*;
use crate::task_server::{
    browser::{memory_fixture, user_memory_fixture},
    tests::fixture_with_user_permissions,
};
use graphit_auth::Permission;
use graphit_core::module_settings::Module;

async fn call(f: &Fixture, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = f
        .client
        .post(format!("{}/api/{path}", f.origin))
        .header(header::ORIGIN, &f.origin)
        .header(header::COOKIE, cookie)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap())
}

#[tokio::test]
async fn web_users_save_edit_share_and_unshare_answers_through_both_admissions() {
    let (_temp, tasks, raw) = fixture_with_user_permissions(
        &[Permission::ManageAuthProfiles],
        &[],
        Some(&[
            Permission::ReadUser,
            Permission::MutateUser,
            Permission::Read(Module::Answer),
            Permission::MutateModule(Module::Answer),
        ]),
    );
    let selection = memory_fixture::selection(&tasks, 0);
    let f = Fixture::with_tasks(policy(), Some((tasks, raw))).await;
    let (server, raw) = f.tasks.as_ref().unwrap();
    user_memory_fixture::provider(server, raw, &f.issuer.origin);
    let cookie = f.login().await;
    *f.issuer.user_status.lock().unwrap() = StatusCode::SERVICE_UNAVAILABLE;
    let (status, saved) = call(
        &f,
        &cookie,
        "user-answers/save",
        json!({"input":{"question":"How are refunds retried?","document":"Refunds retry three times."}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        (&saved["scope"], &saved["revision"]),
        (&json!("user"), &json!(1))
    );
    assert_eq!(saved["title"], "How are refunds retried?");
    let id = saved["id"].clone();
    let calls = f.issuer.project_calls.load(Ordering::SeqCst);
    let (status, edited) = call(
        &f,
        &cookie,
        "user-answers/save",
        json!({"input":{"id":id,"revision":1,"note":"count","replacement":{"quote":{"text":"three"},"text":"five"}}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["revision"], 2);
    // A stale revision is refused; USER Answers never ask the Broker about a project.
    let (status, stale) = call(
        &f,
        &cookie,
        "user-answers/save",
        json!({"input":{"id":id,"revision":1,"document":"Old"}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["error"]["code"], "answer_changed");
    let (_, detail) = call(
        &f,
        &cookie,
        "user-answers/get",
        json!({"input":{"id":id,"thread":true}}),
    )
    .await;
    assert_eq!(detail["answer"]["document"], "Refunds retry five times.");
    assert_eq!(detail["answer"]["origin"]["kind"], "ui");
    let (_, list) = call(&f, &cookie, "user-answers/list", json!({"input":{}})).await;
    assert_eq!(list["total"], 1, "{list}");
    let (_, found) = call(
        &f,
        &cookie,
        "user-answers/search",
        json!({"input":{"text":"refunds"}}),
    )
    .await;
    assert_eq!(found["hits"][0]["id"], id, "{found}");
    assert_eq!(f.issuer.project_calls.load(Ordering::SeqCst), calls);

    // Sharing copies it into the project the Broker admits for writing.
    let (status, shared) = call(
        &f,
        &cookie,
        "user-answers/share",
        json!({"selection":selection,"input":{"id":id}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{shared}");
    assert_eq!(shared["scope"], "project");
    let copy = shared["id"].clone();
    assert!(f.issuer.project_calls.load(Ordering::SeqCst) > calls);
    let (_, project) = call(
        &f,
        &cookie,
        "answers/list",
        json!({"selection":selection,"input":{}}),
    )
    .await;
    assert_eq!(project["total"], 1, "{project}");
    assert_eq!(project["answers"][0]["id"], copy);
    let (_, read) = call(
        &f,
        &cookie,
        "answers/get",
        json!({"selection":selection,"input":{"id":copy}}),
    )
    .await;
    assert_eq!(
        read["answer"]["shared_from"]["user_answer_id"], id,
        "{read}"
    );
    let (status, shares) = call(
        &f,
        &cookie,
        "user-answers/shares",
        json!({"selection":selection,"input":{}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{shares}");
    assert_eq!(shares["mine_total"], 1, "{shares}");
    assert_eq!(shares["mine"][0]["answer"]["id"], id, "{shares}");
    assert_eq!(shares["project"][0]["answer"]["id"], copy, "{shares}");

    // The Broker decides each project read and write.
    f.issuer
        .denied_modules
        .lock()
        .unwrap()
        .push("answer".into());
    let (status, denied) = call(
        &f,
        &cookie,
        "answers/get",
        json!({"selection":selection,"input":{"id":copy}}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    f.issuer.denied_modules.lock().unwrap().clear();
    f.issuer.project_write_grant.store(false, Ordering::Release);
    let (status, refused) = call(
        &f,
        &cookie,
        "answers/unshare",
        json!({"selection":selection,"input":{"id":copy}}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    f.issuer.project_write_grant.store(true, Ordering::Release);
    let (status, unshared) = call(
        &f,
        &cookie,
        "answers/unshare",
        json!({"selection":selection,"input":{"id":copy}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{unshared}");
    assert_eq!(unshared["scope"], "user");
    let mine = unshared["id"].clone();
    let (_, project) = call(
        &f,
        &cookie,
        "answers/list",
        json!({"selection":selection,"input":{}}),
    )
    .await;
    assert_eq!(project["total"], 0, "{project}");
    let (status, deleted) = call(
        &f,
        &cookie,
        "user-answers/delete",
        json!({"input":{"id":mine}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["deleted"], true);
    let (status, gone) = call(
        &f,
        &cookie,
        "user-answers/get",
        json!({"input":{"id":mine}}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{gone}");
    assert_eq!(gone["error"]["code"], "answer_not_found");
    f.finish_tasks().await;
}

// The refine agent is a shell script stand-in.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn web_users_refine_their_answers_and_follow_the_progress() {
    let (_temp, tasks, raw) = fixture_with_user_permissions(
        &[Permission::ManageAuthProfiles],
        &[],
        Some(&[
            Permission::ReadUser,
            Permission::MutateUser,
            Permission::Read(Module::Answer),
            Permission::MutateModule(Module::Answer),
        ]),
    );
    let agent = tempfile::tempdir().unwrap();
    tasks
        .attach_agent(Some(crate::answer_refine::tests::with_agent::agent(
            agent.path(),
            0,
            crate::answer_refine::tests::with_agent::CORRECTED,
        )))
        .unwrap();
    let f = Fixture::with_tasks(policy(), Some((tasks, raw))).await;
    let (server, raw) = f.tasks.as_ref().unwrap();
    user_memory_fixture::provider(server, raw, &f.issuer.origin);
    let cookie = f.login().await;
    *f.issuer.user_status.lock().unwrap() = StatusCode::SERVICE_UNAVAILABLE;
    let (_, saved) = call(
        &f,
        &cookie,
        "user-answers/save",
        json!({"input":{"question":"Which port?","document":"It listens on port 80."}}),
    )
    .await;
    let id = saved["id"].clone();
    let (status, started) = call(
        &f,
        &cookie,
        "answers/refine",
        json!({"input":{"id":id,"intent":"correct","instruction":"Fix the port","quote":{"text":"port 80"},"turn_id":"web-1"}}),
    )
    .await;
    assert!(
        matches!(status, StatusCode::ACCEPTED | StatusCode::OK),
        "{status} {started}"
    );
    assert_eq!(started["turn_id"], "web-1");
    // The stream replays the progress and closes with the final status.
    let events = f
        .client
        .get(format!("{}/api/answers/refine/web-1/events", f.origin))
        .header(header::ORIGIN, &f.origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(events.status(), StatusCode::OK);
    let body = events.text().await.unwrap();
    assert!(
        body.contains("event: opened")
            && body.contains("\"refined\"")
            && body.contains("event: closed"),
        "{body}"
    );
    assert!(body.contains("\"state\":\"completed\""), "{body}");
    let (_, detail) = call(&f, &cookie, "user-answers/get", json!({"input":{"id":id}})).await;
    assert_eq!(detail["answer"]["revision"], 2, "{detail}");
    assert_eq!(detail["answer"]["document"], "It listens on port 8080.");
    // Another user's turn id is not found; without a session nothing starts.
    let missing = f
        .client
        .get(format!("{}/api/answers/refine/other/events", f.origin))
        .header(header::ORIGIN, &f.origin)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let (status, _) = call(
        &f,
        "",
        "answers/refine",
        json!({"input":{"id":id,"intent":"ask","instruction":"Why?"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
