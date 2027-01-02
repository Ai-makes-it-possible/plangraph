//! Compact owner votes alongside the original seat receipts.
use super::{commit_id, record, Common, Item, Step, Vote};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct VoteSummary {
    pub items_sha256: String,
    pub writer_families: Vec<String>,
    pub reader_families: BTreeMap<String, ReaderFamily>,
    pub review_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_run_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ReaderFamily {
    pub seats: u64,
    pub accepted: u64,
    pub high: u64,
    pub med: u64,
    pub low: u64,
}

impl VoteSummary {
    /// Bind the ordered roster without repeating every item and revision in the vote.
    pub fn items_digest(items: &[Item]) -> String {
        crate::review_split::digest(&serde_json::to_vec(items).expect("string-only roster"))
    }
}

impl Step for Vote {
    const FILE: &'static str = "vote.json";
    const GOOD: &'static [&'static str] = &["accepted"];

    /// The compact form stores one reference and counters in place of seat bodies.
    fn valid(&self, common: &Common) -> bool {
        self.summary.as_ref().is_none_or(|summary| {
            let digest = |value: &str| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            };
            self.seats.is_empty()
                && self.waiting.is_empty()
                && commit_id(&self.head)
                && self.basis.is_object()
                && matches!(common.state.as_str(), "accepted" | "refused" | "waiting")
                && digest(&summary.items_sha256)
                && digest(&summary.review_sha256)
                && summary.review_run_id.as_deref().map_or_else(
                    || common.state == "refused" && summary.reader_families.is_empty(),
                    record::valid_run_id,
                )
                && summary
                    .reader_families
                    .values()
                    .all(|family| family.accepted <= family.seats)
        })
    }

    /// Compact votes carry a roster digest in place of the item array.
    fn items_digest(&self) -> Option<&str> {
        self.summary
            .as_ref()
            .map(|summary| summary.items_sha256.as_str())
    }
}

/// Replace a compact vote that still says "waiting" with a refusal, once its run has ended.
/// Any other state, or a legacy vote, is left unchanged.
pub fn refuse_waiting(state: &std::path::Path, run: &str, reason: &str) -> std::io::Result<()> {
    refuse_waiting_until(state, run, reason, None)
}

/// [`refuse_waiting`] whose waits for the run folder and the journal end at `cutoff`.
pub fn refuse_waiting_before(
    state: &std::path::Path,
    run: &str,
    reason: &str,
    cutoff: std::time::Instant,
) -> std::io::Result<()> {
    refuse_waiting_until(state, run, reason, Some(cutoff))
}

fn refuse_waiting_until(
    state: &std::path::Path,
    run: &str,
    reason: &str,
    cutoff: Option<std::time::Instant>,
) -> std::io::Result<()> {
    // An imported copy belongs to the host that wrote it and is never rewritten here.
    let path = super::directory(state, run)?.join(Vote::FILE);
    match super::record_file::read_json(&path) {
        Ok(copy) if copy.get("fetched_from").is_some() => return Ok(()),
        Err(super::record_file::ReadError::Invalid) => {
            return Err(std::io::Error::other("local chain copy unreadable"))
        }
        _ => {}
    }
    let Some(mut vote) =
        super::read::<Vote>(state, run)?.filter(|vote| vote.detail.summary.is_some())
    else {
        return Ok(());
    };
    let reason: String = reason
        .trim()
        .chars()
        .take(128)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let reason = if reason.trim().is_empty() {
        "run ended before the review settled".to_string()
    } else {
        reason
    };
    if vote.common.state == "waiting" {
        vote.common.attempt += 1;
        vote.common.time = chrono::Utc::now();
        vote.common.state = "refused".into();
        vote.common.reason = Some(reason.clone());
    }
    if vote.common.state == "refused" && vote.common.reason.as_deref() == Some(reason.as_str()) {
        match cutoff {
            Some(end) => super::write_before(state, &vote, end)?,
            None => super::write(state, &vote)?,
        }
    }
    Ok(())
}
