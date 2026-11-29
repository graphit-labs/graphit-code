use graphit_auth::store::AuthStoreError;
use graphit_core::{
    file_lock::Cancellation,
    startup_priority::{PriorityOutcome, lower_background_priority},
};
use graphit_daemon::{
    model_child::{ChildOptions, serve_child},
    model_service::ModelServiceError,
};
use std::{io, path::PathBuf};

/// Graphit model service: serve the daemon's authenticated model protocol on stdin/stdout.
/// This process is normally started by graphit daemon.
#[derive(clap::Parser)]
#[command(name = "graphit-model-server")]
struct Arguments {
    /// The installation directory.
    #[arg(value_name = "INSTALLATION")]
    installation: PathBuf,
}

fn main() -> std::process::ExitCode {
    let arguments = <Arguments as clap::Parser>::parse();
    let priority = lower_background_priority();
    for outcome in [priority.cpu(), priority.io()] {
        if let PriorityOutcome::Unavailable(error) = outcome {
            eprintln!("warning: model service startup priority: {error}");
        }
    }
    run(arguments.installation)
}

#[tokio::main(flavor = "current_thread")]
async fn run(root: PathBuf) -> std::process::ExitCode {
    let result = async {
        if root.as_os_str().is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let lifetime = Cancellation::default();
        #[cfg(unix)]
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let signal = async {
            #[cfg(unix)]
            {
                tokio::select! {
                    result = tokio::signal::ctrl_c() => result,
                    _ = terminate.recv() => Ok(()),
                }
            }
            #[cfg(not(unix))]
            tokio::signal::ctrl_c().await
        };
        let serving = serve_child(
            &root,
            ChildOptions::standard()?,
            tokio::io::stdin(),
            tokio::io::stdout(),
            lifetime.clone(),
        );
        tokio::pin!(serving);
        tokio::select! {
            result = &mut serving => result,
            received = signal => {
                lifetime.cancel();
                let result = serving.await;
                received?;
                result
            }
        }
    }
    .await;
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", failure_message(&error));
            std::process::ExitCode::FAILURE
        }
    }
}

fn failure_message(error: &io::Error) -> String {
    let message = format!(
        "error: model service startup/service failed: {:?}",
        error.kind()
    );
    if let Some(model) = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<ModelServiceError>())
    {
        format!("{message}; model=\"{:?}\"", model.kind())
    } else if let Some(auth) = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<AuthStoreError>())
    {
        // Both diagnostics use existing finite variants, never arbitrary cause text.
        format!("{message}; auth_store=\"{auth:?}\"")
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_auth::profile::ProfileError;

    #[test]
    fn startup_diagnostics_distinguish_private_bootstrap_errors_without_source_text() {
        for (cause, expected) in [
            (
                AuthStoreError::Io(io::ErrorKind::PermissionDenied),
                "Io(PermissionDenied)",
            ),
            (
                AuthStoreError::Profile(ProfileError::InvalidDocument),
                "Profile(InvalidDocument)",
            ),
        ] {
            assert_eq!(
                failure_message(&io::Error::other(cause)),
                format!(
                    "error: model service startup/service failed: Other; auth_store=\"{expected}\""
                )
            );
        }
        let unknown = io::Error::other("private-bootstrap-cause-canary");
        assert_eq!(
            failure_message(&unknown),
            "error: model service startup/service failed: Other"
        );
    }
}
