//! The effects of one launch, behind a trait so a tick can be driven without them.
use super::{ClaimError, NoStart, Policy, Run, Task};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// HTTP claim result carries its epoch through compensation; no priority writes.
pub trait Launch {
    fn time_left(&self) -> bool {
        true
    }
    /// Whether the drives take one more writer beside `runs`, asked before every start, or the
    /// refusal. The default has no drives to ask.
    fn may_start(&mut self, _runs: &[Run], _policy: &Policy) -> Result<(), NoStart> {
        Ok(())
    }
    fn claim(&mut self, key: &str) -> Result<u64, ClaimError>;
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, String>;
    /// A failed start reports whether the spawner could already own the claims.
    fn start_with_ownership(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, (String, bool)> {
        self.start(card, brief, claims)
            .map_err(|error| (error, false))
    }
    /// Reserve the status file of one launch exclusively and return its path. `wanted` is the
    /// preferred path; the result is unique among every launch that shares the review
    /// directory. The default has no shared directory to arbitrate and keeps `wanted`.
    fn allocate_status(&mut self, wanted: &str) -> Result<String, String> {
        Ok(wanted.into())
    }
    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String>;
    /// Share the compensation window with the other outstanding original claims.
    fn release_pending(&mut self, key: &str, epoch: u64, _pending: u32) -> Result<(), String> {
        self.release(key, epoch)
    }
    /// Recheck claimed members against committed prerequisites before launch.
    fn parked(&mut self, _claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    /// Reserve one start of every claimed member, or none; the rows name the members held back.
    fn reserve(&mut self, _claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        Ok(Vec::new())
    }
    /// Settle the reservation of a start that failed before the spawner was asked.
    fn abandon(&mut self, _claims: &BTreeMap<String, u64>, _reason: &str) {}
    /// Why no further writer may start now, and whether that is a fault; read before each claim.
    fn start_hold(&mut self) -> Option<(String, bool)> {
        None
    }
    /// Write down a start before the spawner is asked; an error means it must not happen.
    fn record_start(&mut self, _items: &[Task], _status: &str) -> Result<(), (String, bool)> {
        Ok(())
    }
    /// The hold that stopped the last start before the spawner process ran, if one did.
    fn revoked(&mut self) -> Option<(String, bool)> {
        None
    }
    /// Write down what the spawner answered for the start with this status file; returns why the
    /// answer could not be written.
    fn record_result(&mut self, _status: &str, _answer: Result<&Value, &str>) -> Option<String> {
        None
    }
    /// Give back the reservation of a start that a limit or the switch stopped.
    fn stand_down(&mut self, claims: &BTreeMap<String, u64>, reason: &str) {
        self.abandon(claims, reason);
    }
    /// After `key` is claimed: the key of another claimed item (outside `batch`) whose files
    /// overlap `files`. The claimant yields to any such claim, so two hosts claiming at once
    /// never both keep overlapping files. The default has no shared registry to ask.
    fn rival(
        &mut self,
        _key: &str,
        _files: &[String],
        _batch: &[String],
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// The card a launch sends: it names the claims the feeder holds, so that the writer's lane
/// guard adopts them instead of refusing its own keys.
pub(super) fn launch_card(
    card: &Value,
    claims: &BTreeMap<String, u64>,
    claimant: Option<&str>,
) -> Value {
    let mut sent = card.clone();
    sent["claim_epochs"] = json!(claims);
    if let Some(claimant) = claimant {
        sent["claimant"] = json!(claimant);
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launch_card_names_the_claims_the_feeder_holds() {
        let claims = BTreeMap::from([("plangraph:A".to_owned(), 19)]);
        let card = launch_card(
            &json!({"item_keys":["plangraph:A"], "claimant":"other"}),
            &claims,
            Some("fixture-worker"),
        );
        assert_eq!(card["claim_epochs"], json!({"plangraph:A":19}));
        assert_eq!(card["claimant"], "fixture-worker");
        assert_eq!(card["item_keys"], json!(["plangraph:A"]));
    }
}
