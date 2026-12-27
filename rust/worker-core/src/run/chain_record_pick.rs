//! Stable feeder pick identity and placed-run authorization.

use super::{nonblank, validate, Item, Pick, Receipt};
use crate::workspace_resolver::resolve_commit_sha_before;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io, path::Path, time::Instant};

impl Pick {
    /// Fingerprint the Keeper inputs to selection and the brief across claim and return.
    pub fn item_start_digest(row: &Value) -> String {
        let fields = [
            "depends_on",
            "prerequisites_reviewed",
            "prerequisites",
            "operator",
            "waits_on_operator",
            "wish",
            "serves",
            "title",
            "description",
            "note",
            "done_criteria",
            "files",
            "priority",
            "review_tier",
            "risk_tags",
            "pr_state",
            "pr",
            "pr_url",
            "pr_number",
            "pull_request",
            "open_pr",
            "ci_fix",
            "in_merge_batch",
            "merge_batch",
            "category",
        ];
        // Keep the old open-item fingerprint layout. Check the actual state at admission.
        let mut inputs = json!(std::iter::once(Value::String("open".into()))
            .chain(fields.map(|field| row[field].clone()))
            .collect::<Vec<_>>());
        inputs.sort_all_objects();
        format!("{:x}", Sha256::digest(inputs.to_string()))
    }

    /// Require the selected inputs and the original revision on a first dispatch.
    pub fn matches_item(&self, item: &Item, row: &Value) -> bool {
        self.item_start_digest
            .as_ref()
            .is_none_or(|expected| Self::item_start_digest(row) == *expected)
            && ((self.previous_unstarted_run.is_some() && self.item_start_digest.is_some())
                || row["updated_at"] == item.revision)
    }
}

impl Receipt<Pick> {
    /// Read a named pick and verify its card pins without opening the checkout.
    pub fn from_batch_card(card: &Value) -> Result<Option<Self>, String> {
        if ["chain_pick", "pick_digest", "pick_sender_host"]
            .into_iter()
            .all(|field| card.get(field).is_none())
        {
            return Ok(None);
        }
        let pick: Self = serde_json::from_value(card["chain_pick"].clone())
            .map_err(|_| "invalid chain_pick on the launch card")?;
        pick.check_batch_card(card)?;
        Ok(Some(pick))
    }

    /// Pin the exact step configuration on the first authorization and require it on retry.
    pub fn pin_batch_steps(&mut self, steps: &Value) -> Result<(), String> {
        let digest = batch_steps_digest(steps).ok_or("missing pick batch steps")?;
        if self
            .detail
            .batch_steps_digest
            .as_ref()
            .is_some_and(|saved| *saved != digest)
        {
            return Err("pick batch steps differ from the saved pick".into());
        }
        self.detail.batch_steps_digest = Some(digest);
        Ok(())
    }

    /// Verify the single-item roster and exact stored step configuration on a launch card.
    fn check_batch_card(&self, card: &Value) -> Result<(), String> {
        let batch = &self.common.batch_id;
        let steps = &card["batch_steps"];
        let [item] = self.common.items.as_slice() else {
            return Err("pick must name one item".into());
        };
        if card["pick_digest"] != self.pick_digest() {
            return Err("pick digest differs from chain_pick".into());
        }
        if !card["pick_sender_host"].as_str().is_some_and(nonblank) {
            return Err("missing pick sender host".into());
        }
        if !card["claim_epochs"].is_null()
            && !card["claim_epochs"]
                .as_object()
                .is_some_and(|epochs| epochs.is_empty())
        {
            return Err("pick launch cannot carry supplied claim epochs".into());
        }
        if card["batch_id"] != *batch
            || card["item_keys"] != json!([item.key])
            || steps["batch_key"] != *batch
            || steps["repo"] != self.common.repository
        {
            return Err("pick roster or repository differs from the launch card".into());
        }
        if batch_steps_digest(steps)
            .as_ref()
            .zip(self.detail.batch_steps_digest.as_ref())
            .is_none_or(|(actual, expected)| actual != expected)
        {
            return Err("pick batch steps differ from the saved pick".into());
        }
        steps["base"].as_str().ok_or("missing pick batch base")?;
        card["base_ref"].as_str().ok_or("missing pick base ref")?;
        card["repo"].as_str().ok_or("missing pick checkout")?;
        Ok(())
    }

    /// Resolve the incoming checkout ref and return the commit it proves for this launch.
    pub fn resolve_batch_base(card: &Value, work: Option<Instant>) -> Result<String, String> {
        let reference = card["base_ref"].as_str().ok_or("missing pick base ref")?;
        let repo = card["repo"].as_str().ok_or("missing pick checkout")?;
        let resolved =
            resolve_commit_sha_before(Path::new(repo), reference, work).map_err(|error| {
                format!("cannot resolve pick base ref in the launch checkout: {error}")
            })?;
        if card["batch_steps"]["base"] != resolved {
            return Err("pick base ref resolves to a different commit".into());
        }
        Ok(resolved)
    }

    /// Identify the immutable pick across the feeder and the placed launcher's receipts.
    pub fn pick_digest(&self) -> String {
        let pins = json!([
            self.common.schema,
            self.common.batch_id,
            self.common.repository,
            self.common.items,
            self.detail.wish,
            self.detail.card_digest,
            self.detail.brief_digest,
            self.detail.created,
            self.detail.expires,
        ]);
        let mut digest = Sha256::new();
        digest.update(pins.to_string());
        if let Some(item) = &self.detail.item_start_digest {
            digest.update(item);
        }
        if let Some(steps) = &self.detail.batch_steps_digest {
            digest.update(b"batch_steps:");
            digest.update(steps);
        }
        format!("{:x}", digest.finalize())
    }

    /// Validate the sender's authorization and bind the immutable pick to its placed run.
    pub fn authorize(&self, run: &str) -> io::Result<Self> {
        validate(self, &self.common.batch_id)?;
        if self.common.state != "picked"
            || self.common.attempt != 1
            || !(self.detail.created..self.detail.expires).contains(&self.common.time)
            || !nonblank(&self.detail.start_given_by)
            || crate::redact::redact(&self.detail.start_given_by) != self.detail.start_given_by
        {
            return Err(io::Error::other("invalid pick start authorization"));
        }
        let mut receipt = self.clone();
        receipt.common.writer_run_id = run.into();
        validate(&receipt, run)?;
        Ok(receipt)
    }
}

/// Canonicalize the complete batch-step object before fingerprinting it.
fn batch_steps_digest(steps: &Value) -> Option<String> {
    if !steps.is_object() {
        return None;
    }
    let mut steps = steps.clone();
    steps.sort_all_objects();
    Some(format!("{:x}", Sha256::digest(steps.to_string())))
}
