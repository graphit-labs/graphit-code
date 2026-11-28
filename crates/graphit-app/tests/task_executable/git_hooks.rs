//! Git hooks bind records to commits: branch records merge with their branch.
use super::*;

fn command(f: &Fixture, executable: &str, args: &[&str]) -> Result<std::process::Output> {
    let source = f.command();
    let mut child = Command::new(executable);
    child
        .env_clear()
        .current_dir(f.projects[0].root())
        .args(args);
    for (key, value) in source.get_envs() {
        if let Some(value) = value {
            child.env(key, value);
        }
    }
    let path = std::env::join_paths(
        std::iter::once(
            std::path::Path::new(env!("CARGO_BIN_EXE_graphit"))
                .parent()
                .unwrap()
                .to_owned(),
        )
        .chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
    )?;
    child.env("PATH", path);
    let output = child.output()?;
    assert!(
        output.status.success(),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
fn git(f: &Fixture, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(command(f, "git", args)?.stdout)?)
}
fn graphit_git(f: &Fixture, args: &[&str]) -> Result {
    let args = std::iter::once("git")
        .chain(args.iter().copied())
        .collect::<Vec<_>>();
    command(f, env!("CARGO_BIN_EXE_graphit"), &args)?;
    Ok(())
}
fn create(f: &Fixture, key: &str, version: &str) -> Result<String> {
    let session = f.json(&[
        "--project-version",
        version,
        "task",
        "save",
        "--kind",
        "session",
        "--title",
        key,
        "--description",
        "Git hook integration",
        "--strategy",
        "native Git events",
    ])?;
    let task = f.json(&[
        "--project-version",
        version,
        "task",
        "save",
        "--kind",
        "task",
        "--session-id",
        id(&session),
        "--title",
        key,
        "--description",
        "Git notification preserves the record",
        "--task-type",
        "TASK",
        "--priority",
        "1",
    ])?;
    Ok(id(&task).to_owned())
}
fn main_tasks(f: &Fixture) -> Result<String> {
    Ok(f.json(&[
        "--project-version",
        "main",
        "task",
        "find",
        "--kind",
        "task",
    ])?
    .to_string())
}

#[tokio::test(flavor = "current_thread")]
async fn native_git_hooks_keep_record_snapshots_checkout_rewrite_and_merge() -> Result {
    let f = Fixture::new().await?;
    ConfigStore::project(&f.projects[0])?.set(
        ConfigKey::new("githooks")?,
        json!({
            "post-commit":["printf x >> commit-hook-count"],
            "post-rewrite":["cat > rewrite-payload"],
            "post-checkout":["printf x >> checkout-hook-count"],
            "post-merge":["printf x >> merge-hook-count"]
        }),
        Duration::from_secs(5),
        &Cancellation::default(),
    )?;
    let daemon = f.daemon().await?;
    let main = create(&f, "main-record", "main")?;
    graphit_git(&f, &["install"])?;
    git(
        &f,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "main hook snapshot",
        ],
    )?;
    let old = git(&f, &["rev-parse", "HEAD"])?;
    git(
        &f,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--amend",
            "--allow-empty",
            "-m",
            "amended hook snapshot",
        ],
    )?;
    let new = git(&f, &["rev-parse", "HEAD"])?;
    assert_eq!(
        fs::read_to_string(f.projects[0].root().join("rewrite-payload"))?,
        format!("{} {}\n", old.trim(), new.trim())
    );
    assert_eq!(
        fs::read_to_string(f.projects[0].root().join("commit-hook-count"))?,
        "xx"
    );
    git(&f, &["switch", "feature"])?;
    let feature = create(&f, "feature-record", "feature")?;
    git(
        &f,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "feature hook snapshot",
        ],
    )?;
    git(&f, &["switch", "main"])?;
    let view = main_tasks(&f)?;
    assert!(view.contains(&main));
    assert!(!view.contains(&feature));
    git(
        &f,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "merge",
            "--no-edit",
            "feature",
        ],
    )?;
    let view = main_tasks(&f)?;
    assert!(view.contains(&main));
    assert!(view.contains(&feature));
    assert_eq!(
        git(
            &f,
            &[
                "config",
                "--local",
                "--get-all",
                "hook.graphit--post-commit.event"
            ]
        )?,
        "post-commit\n"
    );
    assert_eq!(
        fs::read_to_string(f.projects[0].root().join("merge-hook-count"))?,
        "x"
    );
    daemon.stop().await
}
