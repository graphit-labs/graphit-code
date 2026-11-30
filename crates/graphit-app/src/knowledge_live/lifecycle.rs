use super::service::LiveSessionService;
use std::{sync::Arc, time::Instant};

impl LiveSessionService {
    /// First stop new runs and signal the admitted operations; Root then joins its Source jobs.
    pub fn request_stop(&self) {
        self.stop.cancel();
        let Ok(slots) = self.slots.lock() else {
            return;
        };
        for slot in slots.values() {
            if let Ok(state) = slot.try_lock() {
                if let Some(original) = &state.preparing_original {
                    original.cancellation().cancel();
                }
                if let Some(cancel) = &state.active {
                    cancel.cancel();
                }
            }
        }
    }
    /// Call after the owning Source jobs have joined. A live future, pending IO,
    /// retained child, missing EOF or failed join remains incomplete.
    /// Ready workspaces stay private on disk for native Load's same-cwd contract;
    /// opening them again requires fresh Auth and fresh Core identity captures.
    pub async fn shutdown(&self, deadline: Instant) -> bool {
        self.request_stop();
        // Map access is synchronous and short. Contention with another stop
        // request is not a pending execution; release it before joining slots.
        let slots = match self.slots.lock() {
            Ok(slots) => slots.values().map(Arc::clone).collect::<Vec<_>>(),
            Err(_) => return false,
        };
        let mut complete = true;
        for slot in slots {
            match slot.try_lock() {
                // A still-live turn future (the agent process ends with it) or a
                // preparation prevents shutdown.
                Ok(state) => {
                    if state.preparing_original.is_some()
                        || (state.active.is_some() && !state.abandoned && state.terminal.is_none())
                    {
                        complete = false;
                    }
                }
                Err(_) => complete = false,
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
        complete
    }
}
