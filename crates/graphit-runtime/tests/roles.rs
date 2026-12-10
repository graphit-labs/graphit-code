use graphit_core::{brand::Brand, file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use graphit_runtime::{InstructionModule, ManagedRole, RoleError, compose_role};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const ROLES: [ManagedRole; 3] = [
    ManagedRole::Scout,
    ManagedRole::Tracker,
    ManagedRole::Scribe,
];
fn request() -> SnapshotContext {
    SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        Cancellation::default(),
    )
}

#[test]
fn default_and_alternate_brands_compose_only_three_deterministic_roles() {
    for brand in [Brand::default(), Brand::new("demo-tools").unwrap()] {
        let req = request();
        for role in ROLES {
            let first = compose_role(role, &brand, &req).unwrap();
            let second = compose_role(role, &brand, &req).unwrap();
            assert_eq!(first.role(), role);
            assert_eq!(first.name(), format!("{}-{}", brand.key(), role.key()));
            assert_eq!(first.name(), second.name());
            assert_eq!(first.body(), second.body());
            assert_eq!(first.summary(), role.summary());
            assert_eq!(first.modules(), role.modules());
            assert_eq!(first.read_only(), role != ManagedRole::Scribe);
            assert_eq!(first.allows_shell(), role == ManagedRole::Tracker);
            let guidance = match role {
                ManagedRole::Scout => "Recall and locate; change nothing.",
                ManagedRole::Tracker => "Assess impact; change nothing.",
                ManagedRole::Scribe => "Write only content the coordinator already decided.",
            };
            assert!(first.body().contains(guidance));
            assert!(
                first
                    .body()
                    .contains(&brand.mcp_tool_name(&["module", "skill"]).unwrap())
            );
            for module in role.modules() {
                assert!(
                    first
                        .body()
                        .contains(&brand.skill_name(module.name()).unwrap())
                );
            }
            for forbidden in [
                "Standing context",
                "ses-c98a",
                "tsk-9bd4",
                "claim your own task",
            ] {
                assert!(!first.body().contains(forbidden));
            }
        }
    }
    use InstructionModule::{Ast, Hub, Knowledge, Memory, Mesh, Task};
    assert_eq!(
        ManagedRole::Scout.modules(),
        [Memory, Task, Ast, Mesh, Knowledge, Hub]
    );
    assert_eq!(ManagedRole::Tracker.modules(), [Ast, Mesh, Knowledge, Task]);
    assert_eq!(ManagedRole::Scribe.modules(), [Task, Memory]);
}

#[test]
fn all_bodies_carry_the_lean_delegate_protocol() {
    let req = request();
    for role in ROLES {
        let value = compose_role(role, &Brand::default(), &req).unwrap();
        for required in [
            "You are a delegate",
            "Stay in that scope and change only what your role allows.",
            "End your turn when done",
            "do not substitute the CLI",
            "Results are TOON text",
        ] {
            assert!(
                value.body().contains(required),
                "missing generic protocol for {role:?}: {required}"
            );
        }
        for removed in [
            "claim",
            "lease",
            "heartbeat",
            concat!("ai_", "optimized"),
            "idempotency",
        ] {
            assert!(!value.body().contains(removed), "{role:?}: {removed}");
        }
    }
}

#[test]
fn combined_names_accept_64_and_reject_65_before_output_allocation() {
    let req = request();
    for length in [56, 57] {
        let brand = Brand::new(&"a".repeat(length)).unwrap();
        let result = compose_role(ManagedRole::Tracker, &brand, &req);
        if length == 56 {
            assert_eq!(result.unwrap().name().len(), 64);
        } else {
            assert!(matches!(result, Err(RoleError::InvalidName)));
        }
    }
}

#[test]
fn cancellation_before_and_after_composition_uses_the_original_request() {
    let cancellation = Cancellation::default();
    let req = SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        cancellation.clone(),
    );
    let value = compose_role(ManagedRole::Scout, &Brand::default(), &req).unwrap();
    cancellation.cancel();
    for role in ROLES {
        assert!(matches!(
            compose_role(role, &Brand::default(), &req),
            Err(RoleError::Cancelled)
        ));
    }
    assert_eq!(value.role(), ManagedRole::Scout);
}

#[test]
fn an_expired_original_is_not_replaced_during_composition() {
    let req = SnapshotContext::new(Instant::now(), Cancellation::default());
    for role in ROLES {
        assert!(matches!(
            compose_role(role, &Brand::default(), &req),
            Err(RoleError::DeadlineExceeded)
        ));
    }
}

#[test]
fn actual_hub_descriptors_share_one_captured_request_without_authority_fixtures() {
    let cancellation = Cancellation::default();
    let mut hub = RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 8,
            max_nodes: 1000,
            max_scalar_bytes: 8192,
            max_collection_entries: 100,
        },
        &cancellation,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let snapshot = Arc::clone(hub.snapshot());
    let mut expected_input = 0;
    for role in ROLES {
        let value = compose_role(role, &Brand::default(), &snapshot).unwrap();
        let descriptor = hub
            .managed_agent(
                value.name(),
                value.summary(),
                value.body(),
                value.read_only(),
                value.allows_shell(),
            )
            .unwrap();
        assert_eq!(descriptor.name(), value.name());
        assert_eq!(descriptor.description(), value.summary());
        assert_eq!(descriptor.body(), value.body());
        assert_eq!(descriptor.read_only(), value.read_only());
        assert_eq!(descriptor.allows_shell(), value.allows_shell());
        expected_input += value.name().len() + value.summary().len() + value.body().len();
        assert_eq!(hub.input_bytes(), expected_input);
        assert!(Arc::ptr_eq(&snapshot, hub.snapshot()));
    }
    assert_eq!(hub.output_bytes(), 0);
    cancellation.cancel();
    assert!(matches!(
        compose_role(ManagedRole::Scout, &Brand::default(), &snapshot),
        Err(RoleError::Cancelled)
    ));
}
