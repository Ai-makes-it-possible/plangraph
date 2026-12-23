//! Combine the attempts of each family at each part into one result per family and part.
use super::{PartVote, ReviewManifest, SeatVerdict};
use crate::run::record::valid_run_id;
use std::collections::{BTreeMap, BTreeSet};

/// A family holds several attempts at one part: it blocks the part if any of them blocks it.
pub(super) fn family_parts<K: Ord>(
    attempts: impl IntoIterator<Item = (K, SeatVerdict)>,
) -> BTreeMap<K, SeatVerdict> {
    let mut results = BTreeMap::new();
    for (key, verdict) in attempts {
        let slot = results.entry(key).or_insert(verdict);
        if *slot == SeatVerdict::Pass || verdict == SeatVerdict::RequestChanges {
            *slot = verdict;
        }
    }
    results
}

/// Check the run and scope binding shared by votes and guard rejections.
pub(super) fn scope_matches(manifest: &ReviewManifest, digest: &str, vote: &PartVote<'_>) -> bool {
    vote.head == manifest.head
        && vote.manifest_digest == digest
        && valid_run_id(vote.run)
        && manifest
            .parts
            .get(vote.index)
            .is_some_and(|part| part.digest == vote.patch_digest)
}

pub(super) struct Joined<'a> {
    /// The block any family holds on any part.
    pub(super) block: Option<SeatVerdict>,
    /// The parts that enough distinct eligible families passed.
    pub(super) covered: BTreeSet<usize>,
    pub(super) results: BTreeMap<(&'a str, usize), SeatVerdict>,
}

/// Require enough distinct eligible families on every individual scope.
pub(super) fn join_votes<'a>(
    manifest: &ReviewManifest,
    expected_head: &str,
    required: usize,
    votes: impl IntoIterator<Item = PartVote<'a>>,
    eligible: impl Fn(&str) -> bool,
) -> Result<Joined<'a>, String> {
    if expected_head != manifest.head || manifest.parts.len() < 2 {
        return Err("invalid split review range or required families".into());
    }
    let digest = manifest.digest();
    let mut runs = BTreeSet::new();
    let mut attempts = Vec::new();
    for vote in votes {
        if !scope_matches(manifest, &digest, &vote)
            || !eligible(vote.family)
            || !runs.insert(vote.run)
        {
            return Err("split review witness does not match a unique manifest slot".into());
        }
        attempts.push(((vote.family, vote.index), vote.verdict));
    }
    let results = family_parts(attempts);
    let mut coverage = vec![0; manifest.parts.len()];
    for ((_, index), verdict) in &results {
        if *verdict == SeatVerdict::Pass {
            coverage[*index] += 1;
        }
    }
    let covered = coverage
        .into_iter()
        .enumerate()
        .filter_map(|(index, count)| (count >= required).then_some(index))
        .collect();
    let block = [SeatVerdict::RequestChanges, SeatVerdict::Fail]
        .into_iter()
        .find(|outcome| results.values().any(|verdict| verdict == outcome));
    Ok(Joined {
        block,
        covered,
        results,
    })
}
