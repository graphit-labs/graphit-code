//! Duplex ACP child in a Job Object, so the whole tree is terminated together.
use process_wrap::tokio::{ChildWrapper, CommandWrap, JobObject, KillOnDrop};
use std::{io, path::Path, process::ExitStatus};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};

pub(crate) struct Child {
    native: Box<dyn ChildWrapper>,
    tree_joined: bool,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}
pub(crate) fn spawn(command: Command) -> io::Result<Child> {
    // Native Windows EXE resolution accepts an omitted suffix. Explicit batch/script
    // extensions are rejected before spawn; the ACP transport never adds a shell.
    if Path::new(command.as_std().get_program())
        .extension()
        .is_some_and(|extension| !extension.as_encoded_bytes().eq_ignore_ascii_case(b"exe"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop).wrap(JobObject);
    let mut native = command.spawn()?;
    let stdin = native.stdin().take();
    let stdout = native.stdout().take();
    let stderr = native.stderr().take();
    Ok(Child {
        native,
        tree_joined: false,
        stdin,
        stdout,
        stderr,
    })
}
impl Child {
    pub(crate) async fn wait_leader(&mut self) -> io::Result<ExitStatus> {
        // Cancelling this native wait never cancels the SDK's whole-Job completion wait.
        // Borrow the innermost Tokio child through the SDK's safe API.
        let mut leader = self.native.as_mut();
        while std::any::Any::type_id(&*leader) != std::any::TypeId::of::<tokio::process::Child>() {
            leader = leader.inner_mut();
        }
        leader.wait().await
    }
    pub(crate) fn tree_joined(&self) -> bool {
        self.tree_joined
    }
    pub(crate) async fn terminate_and_join(
        &mut self,
        signal_error: &mut Option<io::Error>,
    ) -> io::Result<ExitStatus> {
        // Terminate the owned Job even after its leader exited; never target another PID.
        if let Err(error) = self.native.start_kill() {
            signal_error.get_or_insert(error);
        }
        // Await exactly once inside the retained task: SDK leader caching does not prove
        // descendant completion after cancellation or a failed completion-port wait.
        let joined = self.native.wait().await;
        self.tree_joined = joined.is_ok();
        joined
    }
}
