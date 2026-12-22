//! The 24-hour proof that lets a packet pass while other code moves.
use super::{Slots, Tree, CONFIRMATION_SECONDS};
use serde::{Deserialize, Serialize};

/// Server-recorded proof that the packet was good at one tip.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Confirmation {
    pub tip: String,
    pub slots: Slots,
    pub base: String,
    pub present: Vec<String>,
    pub at: f64,
    pub provenance: String,
}

impl Confirmation {
    /// Within its window: unchanged spec blobs and no vanished declared path. Other code may move.
    pub fn holds(&self, tree: &Tree, id: &str, now: f64) -> bool {
        (0.0..=CONFIRMATION_SECONDS).contains(&(now - self.at))
            && self.slots.md.is_some()
            && self.slots == tree.slots(id)
            && self.present.iter().all(|path| tree.has(path))
    }
}
