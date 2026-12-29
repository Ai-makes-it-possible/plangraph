//! Stable feeder pick identity and local start authorization.

use super::{nonblank, validate, Pick, Receipt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
};

pub const PICK_NOT_STORED: &str = "This pick is not stored on this computer.";
pub const PICK_REASON: &str = "eligible batch selected by the feeder";
/// Named picks select from the landed main tree.
pub const PICK_BASE_REF: &str = "refs/heads/main";
/// The card and brief sealed by a pick receipt, stored beside the run's chain directory.
pub const PICK_INPUT_FILE: &str = "pick-input.json";

/// Locate the feeder's private store, shared by selection and launch admission.
pub fn feeder_pick_state(home: &Path) -> PathBuf {
    home.join(".local/state/plangraph/feeder")
}

/// Name the owner lock shared by batch registration, recovery and pick retirement.
pub fn batch_admission_lock_path(state: &Path, batch: &str, implicit: Option<&str>) -> PathBuf {
    let name = match implicit {
        Some(key) => format!("implicit-{:x}.lock", Sha256::digest(key.as_bytes())),
        None => format!("{:x}.lock", Sha256::digest(batch.as_bytes())),
    };
    state.join("run-lifecycle/batch-admission-locks").join(name)
}

impl Pick {
    /// Fingerprint the stored card before adding the dispatch fields.
    pub fn card_digest(card: &Value) -> String {
        format!("{:x}", Sha256::digest(card.to_string()))
    }

    /// Fingerprint the item definition across Keeper reads and claim lifecycle changes.
    pub fn item_start_digest(row: &Value) -> String {
        let mut inputs = row.clone();
        if let Some(fields) = inputs.as_object_mut() {
            for field in [
                "state",
                "effective_state",
                "epoch",
                "claimed_by",
                "delegate",
                "lease_until",
                "reviewer",
                "review_waiver",
                "round",
                "created_at",
                "updated_at",
                "done_at",
                "claimed_at",
                "heartbeat_at",
                "last_activity",
                "activity",
                "evidence",
                "incidents",
                "reviews",
                "attempts",
                "attempt_cost",
                "worker_run",
                "reviewer_run",
                "writer_model",
                "seat_models",
                "run_ids",
                "exec_run_id",
                "reviewed",
                "merged",
                "merged_on_default",
                "deployment",
                "effective_priority",
                "priority_via",
                "waits_on_operator",
                "answer",
                "corrected_by",
                "fixed_by",
                "unblocks",
                "dep_states",
                "dependents",
                "linked_decisions",
                "superseded_premises",
                "newer_decisions",
                "superseded_contract",
                "work_exists",
                "stale",
                "jev_shadow",
                "jev_agreement",
            ] {
                fields.remove(field);
            }
            // Show annotates each dependency with live state, while snapshot returns its key.
            if let Some(dependencies) = fields.get_mut("depends_on").and_then(Value::as_array_mut) {
                for dependency in dependencies {
                    if let Some(key) = dependency["key"].as_str() {
                        *dependency = json!(key);
                    }
                }
            }
        }
        inputs.sort_all_objects();
        format!("{:x}", Sha256::digest(inputs.to_string()))
    }

    /// Require a complete content digest from selection, including on replay.
    pub fn matches_item(&self, row: &Value) -> bool {
        self.item_start_digest
            .as_ref()
            .is_some_and(|expected| Self::item_start_digest(row) == *expected)
    }
}

impl Receipt<Pick> {
    /// Pick fields are reserved for the Linux native batch route.
    pub fn check_batch_route(card: &Value) -> Result<bool, String> {
        let named = ["chain_pick", "pick_digest"]
            .into_iter()
            .any(|field| card.get(field).is_some());
        if named && (!cfg!(target_os = "linux") || card["run_kind"] != "native-codex") {
            return Err("trial pick requires the Linux native batch route".into());
        }
        Ok(named)
    }

    /// Read a named pick and verify its card pins without opening the checkout.
    pub fn from_batch_card(card: &Value) -> Result<Option<Self>, String> {
        if !Self::check_batch_route(card)? {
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
        if !card["writer_cap"].as_u64().is_some_and(|cap| cap > 0)
            || card["writer_cap"] != steps["writer_cap"]
        {
            return Err("pick writer cap differs from the saved batch steps".into());
        }
        if card["base_ref"] != PICK_BASE_REF || !steps["base"].is_string() {
            return Err("pick base ref must name main and batch steps must pin a commit".into());
        }
        card["repo"].as_str().ok_or("missing pick checkout")?;
        Ok(())
    }

    /// Require this computer's sealed authorization and branch for a checked pick card.
    pub fn check_local_dispatch(&self, home: &Path, card: &Value) -> Result<(), String> {
        let key = &self.common.batch_id;
        let state = feeder_pick_state(home);
        let saved = super::read::<Pick>(&state, key)
            .map_err(|_| "pick receipt unreadable")?
            .ok_or(PICK_NOT_STORED)?;
        if saved.common.state != "dispatching" || *self != saved.for_run(key) {
            return Err("launch card differs from the stored trial pick".into());
        }
        if crate::host_launch::feeder_off(home) {
            return Err("kill_switch".into());
        }
        let directory = super::record::run_dir(&state, key).map_err(|_| PICK_NOT_STORED)?;
        let input = super::record_file::read_json(&directory.join(PICK_INPUT_FILE))
            .map_err(|_| "pick input unreadable")?;
        let stored_card = &input["card"];
        if Pick::card_digest(stored_card) != saved.detail.card_digest {
            return Err("pick_digest_changed".into());
        }
        if !stored_card["push_ref"].is_string() || card["push_ref"] != stored_card["push_ref"] {
            return Err("pick branch differs from the stored card".into());
        }
        Ok(())
    }

    /// Project the feeder's current authorization into the writer run's receipt.
    pub fn for_run(&self, run: &str) -> Self {
        let mut receipt = self.clone();
        receipt.common.writer_run_id = run.into();
        receipt.common.attempt = 1;
        receipt.common.state = "picked".into();
        receipt.common.reason = Some(PICK_REASON.into());
        receipt
    }

    /// Identify the immutable pick across the feeder and the local writer's receipts.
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
        if let Some(epoch) = self.detail.item_epoch {
            digest.update(b"item_epoch:");
            digest.update(epoch.to_be_bytes());
        }
        if let Some(steps) = &self.detail.batch_steps_digest {
            digest.update(b"batch_steps:");
            digest.update(steps);
        }
        format!("{:x}", digest.finalize())
    }

    /// Validate the start authorization and bind the immutable pick to its writer run.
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
