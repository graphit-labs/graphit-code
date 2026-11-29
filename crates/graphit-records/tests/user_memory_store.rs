#[path = "user_memory_store/automatic.rs"]
mod automatic;
#[path = "user_memory_store/fenced.rs"]
mod fenced;
#[path = "user_memory_store/fixture.rs"]
mod fixture;
#[path = "user_memory_store/history.rs"]
mod history;
#[path = "user_memory_store/hybrid.rs"]
mod hybrid;
#[path = "user_memory_store/integrity.rs"]
mod integrity;
#[path = "user_memory_store/ordinary.rs"]
mod ordinary;
#[path = "user_memory_store/references.rs"]
mod references;
#[path = "user_memory_store/search.rs"]
mod search;

use fixture::*;
use graphit_records::memory_store::*;
use graphit_records::user_memory_store::*;

macro_rules! incoming {
    ($f:ident,$ctx:ident,$read:ident,$write:ident) => {
        let $read = $f.incoming(&$ctx).await;
        let $write = $read.clone();
    };
}
pub(crate) use incoming;
