//! A daemon started in its own session that outlives this process once committed.
use crate::{Limits, Request, Tree, command};
use process_wrap::tokio::ProcessSession;
use std::{
    io,
    process::{ExitStatus, Stdio},
};

/// A detached child during startup. Dropping it before [`Detached::commit`] kills its session.
pub struct Detached {
    tree: Tree,
    limits: Limits,
}
impl std::fmt::Debug for Detached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Detached")
            .field("pid", &self.pid())
            .finish()
    }
}

/// Spawn `request` with null stdio in a new session. Its stdin is ignored.
pub fn spawn_detached(request: Request) -> io::Result<Detached> {
    if !request.program.is_absolute()
        || !request.cwd.is_absolute()
        || request.limits.cleanup.is_zero()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut command = command(&request, Stdio::null(), Stdio::null(), Stdio::null());
    command.wrap(ProcessSession);
    Ok(Detached {
        tree: Tree::from_command(command)?,
        limits: request.limits,
    })
}
impl Detached {
    pub fn pid(&self) -> u32 {
        self.tree.child.id().unwrap_or_default()
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.tree.child.try_wait()
    }
    /// Hand the running daemon over: it is no longer killed on drop. Tokio reaps it on exit.
    pub fn commit(mut self) {
        self.tree.reaped = true;
    }
    /// Stop the session within the request's grace and cleanup bounds.
    pub async fn cancel(mut self) -> Option<ExitStatus> {
        self.tree.terminate(self.limits).await
    }
}
