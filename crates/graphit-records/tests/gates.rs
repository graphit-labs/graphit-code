use graphit_records::gates::{GateError, GateGraph, TaskFact, TaskStatus};

fn task<'a>(id: &'a str, status: TaskStatus, dependencies: &'a [&'a str]) -> TaskFact<'a> {
    TaskFact {
        id,
        session_id: "s",
        parent_id: None,
        status,
        dependencies,
    }
}

#[test]
fn open_task_is_ready_only_when_every_dependency_is_completed() {
    use TaskStatus::*;
    for (dependency, ready) in [
        (Open, false),
        (InProgress, false),
        (Completed, true),
        (Cancelled, false),
    ] {
        let facts = [task("a", dependency, &[]), task("b", Open, &["a"])];
        let graph = GateGraph::new(&facts).unwrap();
        assert_eq!(graph.ready("b").unwrap(), ready, "{dependency:?}");
        assert_eq!(graph.ready("a").unwrap(), dependency == Open);
    }
    for status in [InProgress, Completed, Cancelled] {
        let facts = [task("a", status, &[])];
        assert!(!GateGraph::new(&facts).unwrap().ready("a").unwrap());
    }
}

#[test]
fn children_never_block_a_ready_parent() {
    let mut child = task("child", TaskStatus::Open, &[]);
    child.parent_id = Some("parent");
    let facts = [task("parent", TaskStatus::Open, &[]), child];
    let graph = GateGraph::new(&facts).unwrap();
    assert!(graph.ready("parent").unwrap());
    assert!(graph.ready("child").unwrap());
}

#[test]
fn cycles_include_dependency_and_parent_edges() {
    let facts = [
        task("a", TaskStatus::Open, &["b"]),
        task("b", TaskStatus::Open, &["a"]),
    ];
    assert_eq!(GateGraph::new(&facts).err(), Some(GateError::InvalidFacts));
    // A child closes before its parent, so it cannot also wait for that parent.
    let mut child = task("child", TaskStatus::Open, &["parent"]);
    child.parent_id = Some("parent");
    let facts = [task("parent", TaskStatus::Open, &[]), child];
    assert_eq!(GateGraph::new(&facts).err(), Some(GateError::InvalidFacts));
}

#[test]
fn missing_duplicates_self_edges_and_cross_session_parent_fail_closed() {
    let invalid: Vec<Vec<TaskFact<'_>>> = vec![
        vec![task("a", TaskStatus::Open, &["missing"])],
        vec![task("a", TaskStatus::Open, &["a"])],
        vec![
            task("a", TaskStatus::Open, &[]),
            task("a", TaskStatus::Open, &[]),
        ],
        vec![
            task("a", TaskStatus::Open, &[]),
            task("b", TaskStatus::Open, &["a", "a"]),
        ],
        vec![task(" a", TaskStatus::Open, &[])],
        vec![task("", TaskStatus::Open, &[])],
    ];
    for facts in &invalid {
        assert_eq!(GateGraph::new(facts).err(), Some(GateError::InvalidFacts));
    }
    let mut child = task("child", TaskStatus::Open, &[]);
    child.parent_id = Some("parent");
    child.session_id = "other";
    let facts = [task("parent", TaskStatus::Open, &[]), child];
    assert_eq!(GateGraph::new(&facts).err(), Some(GateError::InvalidFacts));
    let facts = [task("a", TaskStatus::Open, &[])];
    let graph = GateGraph::new(&facts).unwrap();
    assert_eq!(graph.ready("absent"), Err(GateError::MissingTask));
    assert_eq!(graph.ready(" a"), Err(GateError::InvalidFacts));
}

#[test]
fn long_chain_is_iterative() {
    let ids: Vec<String> = (0..50_000).map(|n| format!("t{n}")).collect();
    let deps: Vec<[&str; 1]> = ids.iter().map(|id| [id.as_str()]).collect();
    let facts: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(n, id)| {
            task(
                id,
                TaskStatus::Completed,
                if n == 0 { &[] } else { &deps[n - 1][..] },
            )
        })
        .collect();
    assert!(GateGraph::new(&facts).is_ok());
}
