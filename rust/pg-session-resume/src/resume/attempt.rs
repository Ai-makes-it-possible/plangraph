//! Durable attempts and per-lane retry history.

use super::MAX_ATTEMPTS;
use crate::launch::{valid_claim, Claim};
use crate::record::Record;
use crate::transcript::Transcript;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Attempt {
    #[serde(flatten)]
    pub(super) claim: Claim,
    pub(super) transcript: Option<Transcript>,
    pub(super) number: u64,
    pub(super) claimed_at: Option<u64>,
    pub(super) failed_at: Option<u64>,
    pub(super) failure: Option<String>,
}

impl Attempt {
    /// Read a durable claim and retain malformed evidence as an explicit refusal.
    pub(super) fn read(rec: &Record) -> Result<Option<Self>, &'static str> {
        let Some(value) = rec
            .resume()
            .and_then(|r| r.get("claim"))
            .filter(|v| !v.is_null())
        else {
            return Ok(None);
        };
        let attempt: Self =
            serde_json::from_value(value.clone()).map_err(|_| "claim-record-invalid")?;
        if !valid_claim(&attempt.claim.id)
            || attempt.number == 0
            || attempt.number > MAX_ATTEMPTS
            || attempt.failed_at.is_some() != attempt.failure.is_some()
            || rec.lane().as_deref() != Some(&attempt.claim.lane)
            || rec.resume_str("head") != Some(&attempt.claim.head)
            || rec.resume_str("handle") != rec.handle()
            || attempt.claim.round <= rec.resume_round()
        {
            return Err("claim-record-invalid");
        }
        Ok(Some(attempt))
    }

    /// Keep the old round's attempt ceiling when a different pair becomes eligible.
    pub(super) fn archive_previous(&self, rec: &mut Record) {
        let Ok(Some(previous)) = Self::read(rec) else {
            return;
        };
        if previous.claim.round == self.claim.round || previous.failed_at.is_none() {
            return;
        }
        let mut history = rec.value["resume_failed_rounds"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        history.insert(previous.claim.round.to_string(), json!({
            "lane": previous.claim.lane, "number": previous.number, "failed_at": previous.failed_at
        }));
        rec.set("resume_failed_rounds", Value::Object(history));
    }
}

/// Find the largest known attempt number for this round, even after another round was admitted.
pub(super) fn previous_attempts<'a>(
    rows: &[Record],
    attempts: impl Iterator<Item = &'a Attempt>,
    lane: &str,
) -> BTreeMap<u64, (u64, u64)> {
    let archived = rows
        .iter()
        .filter_map(|row| row.value["resume_failed_rounds"].as_object())
        .flat_map(|history| history.iter())
        .filter(|(_, old)| old["lane"] == lane)
        .filter_map(|(key, old)| {
            Some((
                key.parse().ok()?,
                (old["number"].as_u64()?, old["failed_at"].as_u64()?),
            ))
        });
    let failed = attempts.filter_map(|a| Some((a.claim.round, (a.number, a.failed_at?))));
    let mut result = BTreeMap::new();
    for (round, attempt) in failed.chain(archived) {
        let latest = result.entry(round).or_insert(attempt);
        *latest = (*latest).max(attempt);
    }
    result
}
