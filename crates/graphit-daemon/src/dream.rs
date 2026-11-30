//! PROJECT Dream: validated proposals and their admitted automatic Memory effects.
pub mod recipe;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod user;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub use user::UserApplication;

use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use graphit_records::memory_store::{
    AutomaticDeleteOutcome, MemoryFoldReceipt, MemoryStoreError, MemoryStoreWriteLimits,
    NativeMemoryStore,
};
use std::sync::Arc;

#[derive(Debug)]
pub enum AppliedOperation {
    Fold(MemoryFoldReceipt),
    Delete(AutomaticDeleteOutcome),
}

/// A validated sequence retained in RAM across uncertain effects.
/// The cursor advances only after an actual SDK receipt or domain refusal.
pub struct Application {
    recipe: recipe::PreparedRecipe,
    next: usize,
    receipts: Vec<AppliedOperation>,
}
impl Application {
    pub fn new(recipe: recipe::PreparedRecipe) -> Self {
        Self {
            recipe,
            next: 0,
            receipts: Vec::new(),
        }
    }
    pub fn receipts(&self) -> &[AppliedOperation] {
        &self.receipts
    }
    pub fn is_complete(&self) -> bool {
        self.next == self.recipe.operations.len()
    }

    /// Reobserves the same Runtime-owned input/key before any replay.
    /// A later failure leaves earlier receipts and the uncertain operation with this owner.
    pub async fn apply(
        &mut self,
        original: &Arc<SnapshotContext>,
        principal: &Principal,
        limits: MemoryStoreWriteLimits,
    ) -> Result<(), MemoryStoreError> {
        original.check()?;
        if limits.max_input_bytes < self.recipe.maximum {
            return Err(MemoryStoreError::Invalid(
                "recipe exceeds captured write policy",
            ));
        }
        while let Some(operation) = self.recipe.operations.get(self.next) {
            let receipt = match operation {
                recipe::Operation::Fold(input) => {
                    let observed = NativeMemoryStore::reobserve_automatic_fold(
                        original,
                        principal,
                        input.clone(),
                        limits,
                    )
                    .await?;
                    AppliedOperation::Fold(match observed {
                        Some(receipt) => receipt,
                        None => {
                            NativeMemoryStore::automatic_fold(
                                original,
                                principal,
                                input.clone(),
                                limits,
                            )
                            .await?
                        }
                    })
                }
                recipe::Operation::Delete(id, input) => {
                    let observed = NativeMemoryStore::reobserve_automatic_delete(
                        original,
                        principal,
                        *id,
                        input.clone(),
                        limits,
                    )
                    .await?;
                    AppliedOperation::Delete(match observed {
                        Some(effect) => AutomaticDeleteOutcome::Deleted(effect),
                        None => {
                            NativeMemoryStore::automatic_delete(
                                original,
                                principal,
                                *id,
                                input.clone(),
                                limits,
                            )
                            .await?
                        }
                    })
                }
            };
            self.receipts.push(receipt);
            self.next += 1;
        }
        original.check()?;
        Ok(())
    }
}
