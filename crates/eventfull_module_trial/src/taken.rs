//! The sink of the trial contract.

use std::sync::Mutex;

use eventfull_module_trial_api::Taken;
use wire_weaver::call::{ItemSource, next_item};
use wire_weaver::shrink_wrap::tail_bytes::TailBytesOwned;

/// Counts what the sink takes.
#[derive(Debug, Default)]
pub struct Counted(Mutex<Taken>);

impl Counted {
    /// Takes `items` to their end.
    ///
    /// # Panics
    ///
    /// Another thread panicked while it counted.
    pub async fn take(&self, mut items: ItemSource<TailBytesOwned>) {
        while let Some(TailBytesOwned(item)) = next_item(&mut items).await {
            let mut taken = self.0.lock().expect("nothing panics while it counts");
            taken.bytes += item.len() as u64;
            taken.sum += item.iter().copied().map(u64::from).sum::<u64>();
        }
    }

    /// What came so far.
    ///
    /// # Panics
    ///
    /// Another thread panicked while it counted.
    pub fn taken(&self) -> Taken {
        *self.0.lock().expect("nothing panics while it counts")
    }
}
