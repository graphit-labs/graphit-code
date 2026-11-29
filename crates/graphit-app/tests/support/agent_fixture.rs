//! Cargo-produced native wire peer; scenarios contain data, never executable scripts.
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn install(program: &Path, scenario: Value) {
    let binary = PathBuf::from(
        std::env::var_os("GRAPHIT_TEST_APP_AGENT_FIXTURE")
            .expect("cargo xtask cargo test must emit the app-agent-fixture target"),
    );
    assert!(binary.is_absolute() && binary.is_file());
    copy_executable(&binary, program);
    std::fs::write(
        program.with_extension("fixture.json"),
        serde_json::to_vec(&scenario).unwrap(),
    )
    .unwrap();
}

/// Copies an executable without ever holding a writable descriptor on it in this process.
///
/// A sibling test thread that forks while this process holds such a descriptor passes it to the
/// child until that child execs, and executing the copy meanwhile fails with ETXTBSY. `cp` writes
/// and closes the copy in its own process, which has exited before this returns.
#[cfg(unix)]
pub fn copy_executable(from: &Path, to: &Path) {
    let status = std::process::Command::new("cp")
        .arg("--")
        .arg(from)
        .arg(to)
        .status()
        .unwrap();
    assert!(status.success(), "cp {from:?} {to:?}: {status}");
}
#[cfg(not(unix))]
pub fn copy_executable(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
}
