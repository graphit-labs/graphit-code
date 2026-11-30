//! Hook output for every agent's context channel, from the agent registry.
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::agents::{HookEvent, NativeBinding, Wire};
use graphit_runtime::{OutputContext, OutputError, OutputLimits, OutputMessage, encode};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn request() -> SnapshotContext {
    SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        Cancellation::default(),
    )
}
fn limits() -> OutputLimits {
    OutputLimits {
        max_context_bytes: 16_384,
        max_output_bytes: 32_768,
    }
}
const BODY: &str = "context \"quoted\" \\\n\t\u{0000} 日本語 ação ${literal}";

/// The exact payload each wire produces for `BODY`.
fn expected(wire: Wire, native: &str) -> Option<Value> {
    Some(match wire {
        Wire::HookSpecific => json!({"hookSpecificOutput": {
            "hookEventName": native, "additionalContext": BODY,
        }}),
        Wire::SnakeContext => json!({"additional_context": BODY}),
        Wire::CamelContext => json!({"additionalContext": BODY}),
        Wire::InjectSteps => json!({"injectSteps": [{"systemMessage": BODY}]}),
        Wire::ClineContext => json!({"context": BODY}),
        Wire::VibeContext => json!({"hook_specific_output": {"additional_context": BODY}}),
        Wire::Text | Wire::Observe => return None,
    })
}

#[test]
fn every_context_channel_emits_its_native_payload() {
    let req = request();
    let ctx = OutputContext::new(limits(), &req).unwrap();
    let mut channels = 0;
    for binding in NativeBinding::ALL {
        for hook in binding.spec().hooks.events {
            let result = encode(binding, hook.event, OutputMessage::Context(BODY), &ctx);
            if !hook.wire.injects() {
                assert!(
                    matches!(result, Err(OutputError::ContextUnavailable)),
                    "{binding} {}",
                    hook.native
                );
                let quiet = encode(binding, hook.event, OutputMessage::Quiet, &ctx).unwrap();
                assert!(quiet.bytes().is_empty(), "{binding} {}", hook.native);
                continue;
            }
            channels += 1;
            let bytes = result.unwrap().into_bytes();
            match expected(hook.wire, hook.native) {
                Some(value) => {
                    let actual: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(actual, value, "{binding} {}", hook.native);
                }
                None => assert_eq!(bytes, BODY.as_bytes(), "{binding} {}", hook.native),
            }
            let quiet = encode(binding, hook.event, OutputMessage::Quiet, &ctx).unwrap();
            assert!(quiet.bytes().is_empty());
        }
    }
    assert!(channels >= 30, "only {channels} context channels");
}

#[test]
fn events_an_agent_lacks_are_unsupported() {
    let req = request();
    let ctx = OutputContext::new(limits(), &req).unwrap();
    for (binding, event) in [
        (NativeBinding::Copilot, HookEvent::UserPromptSubmit),
        (NativeBinding::Cursor, HookEvent::UserPromptSubmit),
        (NativeBinding::Grok, HookEvent::SessionStart),
        (NativeBinding::Auggie, HookEvent::SessionStart),
        (NativeBinding::Zed, HookEvent::SessionStart),
        (NativeBinding::Antigravity, HookEvent::UserPromptSubmit),
    ] {
        assert!(matches!(
            encode(binding, event, OutputMessage::Context(BODY), &ctx),
            Err(OutputError::UnsupportedBoundary)
        ));
    }
}

#[test]
fn byte_limits_cover_the_escaped_payload() {
    let req = request();
    let small = OutputContext::new(
        OutputLimits {
            max_context_bytes: 8,
            max_output_bytes: 1024,
        },
        &req,
    )
    .unwrap();
    assert!(matches!(
        encode(
            NativeBinding::Claude,
            HookEvent::SessionStart,
            OutputMessage::Context("more than eight"),
            &small
        ),
        Err(OutputError::LimitExceeded)
    ));
    let tight = OutputContext::new(
        OutputLimits {
            max_context_bytes: 64,
            max_output_bytes: 40,
        },
        &req,
    )
    .unwrap();
    // The JSON envelope pushes this past the output cap; plain text fits.
    let body = "x".repeat(30);
    assert!(matches!(
        encode(
            NativeBinding::Claude,
            HookEvent::SessionStart,
            OutputMessage::Context(&body),
            &tight
        ),
        Err(OutputError::LimitExceeded)
    ));
    assert!(
        encode(
            NativeBinding::Kimi,
            HookEvent::UserPromptSubmit,
            OutputMessage::Context(&body),
            &tight
        )
        .is_ok()
    );
    assert!(matches!(
        encode(
            NativeBinding::Claude,
            HookEvent::SessionStart,
            OutputMessage::Context(" \n\t"),
            &tight
        ),
        Err(OutputError::EmptyContext)
    ));
}

#[test]
fn large_text_remains_exact_across_copy_chunks() {
    let req = request();
    let body = "ação\n日本語".repeat(600);
    let c = OutputContext::new(limits(), &req).unwrap();
    let output = encode(
        NativeBinding::Kimi,
        HookEvent::UserPromptSubmit,
        OutputMessage::Context(&body),
        &c,
    )
    .unwrap();
    assert_eq!(output.bytes(), body.as_bytes());
}

#[test]
fn a_cancelled_request_returns_no_payload() {
    let cancellation = Cancellation::default();
    let req = SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        cancellation.clone(),
    );
    let c = OutputContext::new(limits(), &req).unwrap();
    cancellation.cancel();
    for message in [OutputMessage::Context("after cancel"), OutputMessage::Quiet] {
        assert!(matches!(
            encode(NativeBinding::Claude, HookEvent::SessionStart, message, &c),
            Err(OutputError::Cancelled)
        ));
    }
}
