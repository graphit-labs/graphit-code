use super::*;
use std::sync::Mutex;

fn now() -> Timestamp {
    "2026-12-08T12:00:00Z".parse().unwrap()
}
fn request(args: Value) -> Request {
    let Value::Object(args) = args else {
        unreachable!()
    };
    Request::parse(&args, now()).unwrap()
}
fn ms(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_millisecond()
}
fn found(id: &str, updated: Option<&str>) -> Found {
    Found {
        id: id.into(),
        title: format!("title {id}"),
        snippet: None,
        created_at: None,
        updated_at: updated.map(ms),
    }
}
fn outcome(kind: Kind, scope: Scope, found: Vec<Found>) -> Outcome {
    Outcome {
        leg: Leg::new(kind, scope),
        status: Status::Ok,
        version: Some("main".into()),
        found,
    }
}
fn ids(value: &Value) -> Vec<String> {
    value["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| {
            format!(
                "{}:{}",
                hit["kind"].as_str().unwrap(),
                hit["id"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn requests_parse_defaults_dates_and_legs() {
    let plain = request(json!({"text":"retry"}));
    assert_eq!(plain.mode, TextMode::Hybrid);
    assert_eq!(plain.sort, Sort::Relevance);
    assert_eq!(plain.limit, 20);
    assert_eq!(plain.legs().len(), 8);
    assert_eq!(plain.leg_limit(), 20);
    let user = request(json!({"text":"x","scope":"user","kinds":["memory","answer","ast"]}));
    assert_eq!(
        user.legs(),
        [
            Leg::new(Kind::Memory, Scope::User),
            Leg::new(Kind::Answer, Scope::User)
        ]
    );
    let dated = request(json!({"text":"x","since":"2026-12-01","until":"2026-12-07","limit":30}));
    assert_eq!(dated.since, Some(ms("2026-12-01T00:00:00Z")));
    assert_eq!(dated.until, Some(ms("2026-12-07T23:59:59.999Z")));
    assert_eq!(dated.leg_limit(), 50);
    assert_eq!(
        request(json!({"text":"x","since":"7d"})).since,
        Some(ms("2026-12-01T12:00:00Z"))
    );
    assert_eq!(
        request(json!({"text":"x","since":"2w","until":"2026-12-08T10:00:00+02:00"})).until,
        Some(ms("2026-12-08T08:00:00Z"))
    );
    let parse = |args: Value| {
        let Value::Object(args) = args else {
            unreachable!()
        };
        Request::parse(&args, now()).map(drop)
    };
    assert_eq!(parse(json!({"text":" "})), Err("text_required"));
    assert_eq!(parse(json!({"text":"x","limit":0})), Err("invalid_limit"));
    assert_eq!(parse(json!({"text":"x","limit":101})), Err("invalid_limit"));
    assert_eq!(
        parse(json!({"text":"x","since":"soon"})),
        Err("invalid_since")
    );
    assert_eq!(
        parse(json!({"text":"x","since":"2026-12-02","until":"2026-12-01"})),
        Err("since_after_until")
    );
    assert_eq!(
        parse(json!({"text":"x","other":1})),
        Err("invalid_arguments")
    );
}

#[test]
fn leg_arguments_match_each_catalogue_entry() {
    let request = request(json!({"text":"retry","project":"app","since":"1d"}));
    for leg in request.legs() {
        let args = leg.arguments(&request, TextMode::Hybrid);
        assert!(leg.entry().check(&args).is_ok(), "{leg:?} {args:?}");
        // Personal records belong to no project.
        assert_eq!(args.contains_key("project"), leg.scope == Scope::Project);
    }
    let task = Leg::new(Kind::Task, Scope::Project).arguments(&request, TextMode::Fts);
    assert_eq!(
        Value::Object(task),
        json!({"text":"retry","mode":"fts","limit":50,"kind":"task","project":"app"})
    );
    let ast = Leg::new(Kind::Ast, Scope::Project).arguments(&request, TextMode::Semantic);
    assert_eq!(ast["query"], "retry");
}

#[test]
fn rrf_merges_legs_dedups_and_breaks_ties_by_recency() {
    let request = request(json!({"text":"x"}));
    let merged = merge(
        &request,
        vec![
            outcome(
                Kind::Memory,
                Scope::Project,
                vec![
                    found("m1", Some("2026-12-01T00:00:00Z")),
                    found("m2", Some("2026-12-05T00:00:00Z")),
                    // A repeated id keeps its first rank.
                    found("m1", Some("2026-12-01T00:00:00Z")),
                ],
            ),
            outcome(
                Kind::Answer,
                Scope::User,
                vec![found("a1", Some("2026-12-07T00:00:00Z"))],
            ),
            outcome(Kind::Ast, Scope::Project, vec![found("Fn:retry", None)]),
            // The same id in another kind is another record.
            outcome(
                Kind::Task,
                Scope::Project,
                vec![found("m2", Some("2026-11-01T00:00:00Z"))],
            ),
        ],
    );
    // Rank 1 everywhere ties: newest first, undated last; then rank 2.
    assert_eq!(
        ids(&merged),
        [
            "answer:a1",
            "memory:m1",
            "task:m2",
            "ast:Fn:retry",
            "memory:m2"
        ]
    );
    assert_eq!(merged["total"], 5);
    let hits = merged["hits"].as_array().unwrap();
    assert_eq!(hits[0]["score"], json!(1.0 / 61.0));
    assert_eq!(hits[4]["score"], json!(1.0 / 62.0));
    assert_eq!(hits[0]["scope"], "user");
    assert!(hits[0].get("version").is_none());
    assert_eq!(hits[1]["version"], "main");
    assert_eq!(hits[1]["updated_at"], "2026-12-01T00:00:00Z");
    assert!(hits[3]["updated_at"].is_null());
    assert_eq!(merged["legs"][0]["status"], "ok");
    assert_eq!(merged["legs"][0]["count"], 3);
}

#[test]
fn sorts_and_date_filters() {
    let legs = || {
        vec![
            outcome(
                Kind::Memory,
                Scope::Project,
                vec![
                    found("old", Some("2026-01-10T00:00:00Z")),
                    found("new", Some("2026-12-07T00:00:00Z")),
                ],
            ),
            outcome(Kind::Ast, Scope::Project, vec![found("code", None)]),
        ]
    };
    let recent = merge(&request(json!({"text":"x","sort":"recent"})), legs());
    assert_eq!(ids(&recent), ["memory:new", "memory:old", "ast:code"]);
    // Undated code cannot satisfy a date filter.
    let since = merge(&request(json!({"text":"x","since":"2026-06-01"})), legs());
    assert_eq!(ids(&since), ["memory:new"]);
    assert_eq!(since["total"], 1);
    let until = merge(&request(json!({"text":"x","until":"2026-01-10"})), legs());
    assert_eq!(ids(&until), ["memory:old"]);
    let limited = merge(
        &request(json!({"text":"x","limit":1,"sort":"recent"})),
        legs(),
    );
    assert_eq!(ids(&limited), ["memory:new"]);
    assert_eq!(limited["total"], 3);
    let timeline = merge(&request(json!({"text":"x","sort":"timeline"})), legs());
    assert_eq!(ids(&timeline), ["memory:old", "memory:new", "ast:code"]);
    // Eleven months apart: monthly buckets, and code in its own undated bucket.
    assert_eq!(timeline["timeline"]["period"], "month");
    assert_eq!(timeline["timeline"]["buckets"][0]["key"], "2026-01");
    assert_eq!(timeline["timeline"]["buckets"][1]["key"], "2026-12");
    assert_eq!(timeline["timeline"]["undated"]["kinds"]["ast"], 1);
    assert_eq!(timeline["timeline"]["undated"]["ids"][0], "ast:code");
}

#[test]
fn timeline_buckets_have_iso_boundaries() {
    let at = |text: &str| civil(ms(text)).unwrap();
    // 2026-12-06 is a Sunday: the last day of ISO week 49.
    assert_eq!(
        bucket(Period::Week, at("2026-12-06T23:59:59Z")),
        Some((
            "2026-W49".into(),
            "2026-11-30".parse().unwrap(),
            "2026-12-06".parse().unwrap()
        ))
    );
    assert_eq!(
        bucket(Period::Week, at("2026-12-07T00:00:00Z")).unwrap().0,
        "2026-W50"
    );
    // ISO week years: 2027-01-01 (a Friday) still belongs to 2026-W53.
    assert_eq!(
        bucket(Period::Week, at("2027-01-01T00:00:00Z")).unwrap().0,
        "2026-W53"
    );
    assert_eq!(
        bucket(Period::Day, at("2026-12-07T23:59:59.999Z"))
            .unwrap()
            .0,
        "2026-12-07"
    );
    assert_eq!(
        bucket(Period::Month, at("2024-02-10T00:00:00Z")),
        Some((
            "2024-02".into(),
            "2024-02-01".parse().unwrap(),
            "2024-02-29".parse().unwrap()
        ))
    );
    let legs = vec![outcome(
        Kind::Task,
        Scope::Project,
        vec![
            found("a", Some("2026-12-06T23:00:00Z")),
            found("b", Some("2026-12-07T01:00:00Z")),
            found("c", Some("2026-12-07T22:00:00Z")),
        ],
    )];
    let days = merge(
        &request(json!({"text":"x","sort":"timeline"})),
        legs.clone(),
    );
    let buckets = &days["timeline"]["buckets"];
    assert_eq!(days["timeline"]["period"], "day");
    assert_eq!(buckets[0]["key"], "2026-12-06");
    assert_eq!(buckets[1]["key"], "2026-12-07");
    assert_eq!(buckets[1]["count"], 2);
    assert_eq!(buckets[1]["ids"], json!(["task:b", "task:c"]));
    assert!(days["timeline"].get("undated").is_none());
    let weeks = merge(
        &request(json!({"text":"x","sort":"timeline","period":"week"})),
        legs,
    );
    let buckets = &weeks["timeline"]["buckets"];
    assert_eq!(buckets[0]["key"], "2026-W49");
    assert_eq!(buckets[0]["end"], "2026-12-06");
    assert_eq!(buckets[1]["key"], "2026-W50");
    assert_eq!(buckets[1]["start"], "2026-12-07");
    assert_eq!(buckets[1]["kinds"]["task"], 2);
}

#[test]
fn leg_outputs_normalize_to_hits() {
    let tasks = json!({"items":[
        {"kind":"task","id":"T1","title":"Retry","status":"in_progress","created_at":1_700_000_000_000_u64,"updated_at":1_700_000_100_000_u64,"score":1.5},
        {"kind":"session","id":"S1","title":"Other","status":"open","updated_at":1}
    ]});
    let task = super::found(Kind::Task, &tasks);
    assert_eq!(task.len(), 1);
    assert_eq!(task[0].snippet.as_deref(), Some("in_progress"));
    assert_eq!(task[0].updated_at, Some(1_700_000_100_000));
    assert_eq!(super::found(Kind::Session, &tasks)[0].id, "S1");
    let memory = json!({"selection":{},"native":{"state":"published","hits":[
        {"current":{"id":"M1","title":"Queue","body":"  The   queue\nretries ","created_at":5_000_000_000_000_i64,"updated_at":5_000_000_000_001_i64}}
    ]}});
    let memory = super::found(Kind::Memory, &memory);
    assert_eq!(memory[0].snippet.as_deref(), Some("The queue retries"));
    let ast = json!({"kind":"graph","result":{"results":[{"entity_key":"k1","name":"retry","kind":"function","path":"src/q.rs","start_line":4}]}});
    let ast = super::found(Kind::Ast, &ast);
    assert_eq!(ast[0].snippet.as_deref(), Some("function src/q.rs:4"));
    assert_eq!(ast[0].updated_at, None);
    let pages = json!({"state":"hits","hits":[{"slug":"queue","title":"Queue","preview":{"text":"How it retries","truncated":false}}]});
    assert_eq!(
        super::found(Kind::Knowledge, &pages)[0].snippet.as_deref(),
        Some("How it retries")
    );
    let heads = json!({"kind":"published","heads":[{"slug":"queue","updated_at":{"secs_since_epoch":10,"nanos_since_epoch":5_000_000}}]});
    assert_eq!(page_dates(&heads)["queue"], 10_005);
    let answers =
        json!({"hits":[{"id":"A1","title":"Q","snippet":"S","updated_at":"2026-12-01T00:00:00Z"}]});
    assert_eq!(
        super::found(Kind::Answer, &answers)[0].updated_at,
        Some(ms("2026-12-01T00:00:00Z"))
    );
}

/// A scripted surface: the outputs of each catalogue entry by mode.
struct Script {
    calls: Mutex<Vec<(String, Value)>>,
    respond: fn(&str, &Map<String, Value>) -> Result<Value, Value>,
    skip: fn(Leg) -> Option<&'static str>,
}
impl Caller for Script {
    fn skip(&self, leg: Leg) -> Option<&'static str> {
        (self.skip)(leg)
    }
    fn version(&self) -> Option<String> {
        Some("main".into())
    }
    fn call(
        &self,
        entry: &'static Entry,
        args: Map<String, Value>,
    ) -> BoxFuture<'_, Result<Value, Value>> {
        let result = (self.respond)(entry.name, &args);
        self.calls
            .lock()
            .unwrap()
            .push((entry.name.into(), Value::Object(args)));
        Box::pin(async move { result })
    }
}

#[tokio::test]
async fn fan_out_skips_degrades_and_fails_per_leg() {
    let script = Script {
        calls: Mutex::default(),
        respond: |name, args| {
            let fts = args.get("mode") == Some(&json!("fts"));
            match name {
                catalog::TASK_FIND if args["kind"] == "task" && !fts => {
                    Err(json!({"code":"model_unavailable"}))
                }
                catalog::TASK_FIND if args["kind"] == "task" => {
                    Ok(json!({"items":[{"kind":"task","id":"T1","title":"t","updated_at":1}]}))
                }
                // The Broker refuses the module for this web user.
                catalog::TASK_FIND => Err(json!({"error":{"code":"project_access_denied"}})),
                catalog::MEMORY_SEARCH if args["scope"] == "user" => {
                    Err(json!({"error":{"code":"authentication_or_permission_denied"}}))
                }
                catalog::MEMORY_SEARCH if !fts => Ok(
                    json!({"native":{"state":"unavailable","mode":"hybrid","reason":"model_unavailable"}}),
                ),
                catalog::MEMORY_SEARCH => Ok(
                    json!({"native":{"state":"published","hits":[{"current":{"id":"M1","title":"m","body":"b","updated_at":2}}]}}),
                ),
                catalog::ANSWER_SEARCH => Ok(
                    json!({"mode":"fts","degraded":"model_unavailable","hits":[{"id":"A1","title":"a","updated_at":3}]}),
                ),
                catalog::KNOWLEDGE_SEARCH => {
                    Ok(json!({"state":"hits","hits":[{"slug":"page","title":"p"}]}))
                }
                catalog::KNOWLEDGE_LIST => {
                    Ok(json!({"documents":[{"slug":"page","updated_at":"2026-12-01T00:00:00Z"}]}))
                }
                _ => Err(json!({"status":"error","http_status":500,"message":"boom"})),
            }
        },
        skip: |leg| (leg == Leg::new(Kind::Answer, Scope::Project)).then_some("permission"),
    };
    let request = request(json!({"text":"retry"}));
    let value = run(&script, &request, Instant::now() + Duration::from_secs(5)).await;
    let legs: Vec<_> = value["legs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|leg| {
            (
                format!(
                    "{}/{}",
                    leg["kind"].as_str().unwrap(),
                    leg["scope"].as_str().unwrap()
                ),
                leg["status"].as_str().unwrap().to_owned(),
                leg.get("reason")
                    .or(leg.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            )
        })
        .collect();
    let expect =
        |kind: &str, status: &str, why: &str| (kind.to_owned(), status.to_owned(), why.to_owned());
    assert_eq!(
        legs,
        [
            expect("task/project", "degraded", "model_unavailable"),
            expect("session/project", "skipped", "permission"),
            expect("memory/project", "degraded", "model_unavailable"),
            expect("memory/user", "skipped", "permission"),
            expect("answer/project", "skipped", "permission"),
            expect("answer/user", "degraded", "model_unavailable"),
            expect("knowledge/project", "ok", ""),
            expect("ast/project", "failed", "http_500"),
        ]
    );
    let mut found = ids(&value);
    found.sort();
    assert_eq!(
        found,
        ["answer:A1", "knowledge:page", "memory:M1", "task:T1"]
    );
    let page = value["hits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hit| hit["kind"] == "knowledge")
        .unwrap();
    assert_eq!(page["updated_at"], "2026-12-01T00:00:00Z");
    // The skipped leg was never called; the degraded ones ran again in fts.
    let calls = script.calls.lock().unwrap();
    assert!(
        !calls
            .iter()
            .any(|(name, args)| name == catalog::ANSWER_SEARCH && args["scope"] == "project")
    );
    assert_eq!(
        calls
            .iter()
            .filter(|(name, args)| name == catalog::MEMORY_SEARCH && args["mode"] == "fts")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_slow_leg_fails_alone_at_the_deadline() {
    struct Slow;
    impl Caller for Slow {
        fn skip(&self, leg: Leg) -> Option<&'static str> {
            (leg.kind != Kind::Task && leg.kind != Kind::Memory).then_some("unavailable")
        }
        fn version(&self) -> Option<String> {
            None
        }
        fn call(
            &self,
            entry: &'static Entry,
            _: Map<String, Value>,
        ) -> BoxFuture<'_, Result<Value, Value>> {
            let slow = entry.name == catalog::TASK_FIND;
            Box::pin(async move {
                if slow {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                Ok(json!({"hits":[{"current":{"id":"M","title":"m","updated_at":1}}]}))
            })
        }
    }
    let request = request(json!({"text":"x","mode":"fts","scope":"project"}));
    let started = Instant::now();
    let value = run(&Slow, &request, Instant::now() + Duration::from_millis(300)).await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(value["legs"][0]["status"], "failed");
    assert_eq!(value["legs"][0]["code"], "deadline");
    assert_eq!(ids(&value), ["memory:M"]);
}
