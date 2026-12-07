//! Native provider protocol fixture. No shell, interpreter, vendor executable or account.
mod agent_raw_peer;
use serde::Deserialize;
use std::{io, path::PathBuf};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Scenario {
    Kimi {
        program: PathBuf,
        test: String,
    },
    Raw {
        process: Box<agent_raw_peer::Process>,
    },
}

fn main() -> std::process::ExitCode {
    let result = (|| -> io::Result<i32> {
        let file = std::env::current_exe()?.with_extension("fixture.json");
        let scenario: Scenario = serde_json::from_slice(&std::fs::read(file)?)?;
        match scenario {
            Scenario::Raw { process } => tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(agent_raw_peer::run(*process)),
            Scenario::Kimi { program, test } => {
                let args: Vec<_> = std::env::args().skip(1).collect();
                assert_eq!(
                    args,
                    [
                        "web",
                        "--no-open",
                        "--host",
                        "127.0.0.1",
                        "--port",
                        "0",
                        "--log-level",
                        "error"
                    ]
                );
                if let Some(path) = std::env::var_os("KIMI_NATIVE_ARGS") {
                    std::fs::write(path, format!("{}\n", args.join("\n")))?;
                }
                assert!(program.is_absolute() && program.is_file());
                let mut command = std::process::Command::new(program);
                command.args([
                    "--ignored",
                    "--exact",
                    &test,
                    "--nocapture",
                    "--format",
                    "terse",
                ]);
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt;
                    Err(command.exec())
                }
                #[cfg(not(unix))]
                {
                    Ok(command.status()?.code().unwrap_or(1))
                }
            }
        }
    })();
    match result {
        Ok(code) => std::process::ExitCode::from(u8::try_from(code).unwrap()),
        Err(error) => {
            eprintln!("agent fixture failed: {:?}", error.kind());
            std::process::ExitCode::FAILURE
        }
    }
}
