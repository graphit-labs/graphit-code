#[path = "answer_store/fixture.rs"]
mod fixture;
#[path = "answer_store/lifecycle.rs"]
mod lifecycle;
#[path = "answer_store/search.rs"]
mod search;
#[path = "answer_store/share.rs"]
mod share;

use fixture::*;
use graphit_core::file_lock::Cancellation;
use graphit_hub::policy::RequestContext;
use graphit_records::{
    answer_store::{model::*, *},
    memory_attributes::{MemoryAttributes, MemoryClass},
    memory_store::*,
    user_memory_store::NativeUserMemoryStore,
};
use std::{num::NonZeroUsize, time::Duration};

fn memory_input() -> CreateMemory {
    CreateMemory {
        title: "needle memory".into(),
        body: "The needle is in the memory.".into(),
        attributes: MemoryAttributes {
            classification: MemoryClass::Fact,
            mandatory: false,
            important: false,
        },
        tags: Vec::new(),
        references: None,
    }
}
fn head_limits() -> MemoryHeadReadLimits {
    MemoryHeadReadLimits {
        batch_rows: read_limits().batch_rows,
    }
}
