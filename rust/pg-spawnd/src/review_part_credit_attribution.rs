//! Attribute witnessed findings to measured item scopes.
use super::*;
use pg_worker_core::{
    review_finding::{reported, Reported},
    review_split::ReviewPart,
};

/// Enumerate every named possible owner of a measured change.
pub(super) fn owners(ownership: &ReviewPathOwnership) -> Vec<&str> {
    match ownership {
        ReviewPathOwnership::Owned(item) => vec![item],
        ReviewPathOwnership::Ambiguous { candidates, .. } => {
            candidates.iter().map(String::as_str).collect()
        }
    }
}

/// Identify the named integration scopes produced by the review planner.
pub(super) fn is_integration(name: Option<&str>) -> bool {
    name.is_some_and(|name| name == "integration" || name.starts_with("integration-"))
}

/// Match a reader path against the edges pinned for this part.
fn reader_edges<'a>(
    admission: &'a Admission,
    index: usize,
    path: &'a str,
) -> impl Iterator<Item = &'a ReviewReaderEdge> {
    admission
        .integration
        .get(&index)
        .into_iter()
        .flatten()
        .filter(move |edge| edge.reader.as_deref() == Some(path))
}

/// Resolve a path only through measured ownership or pinned contract-reader edges.
fn candidates<'a>(
    admission: &'a Admission,
    index: usize,
    path: &str,
    line: Option<u64>,
) -> (BTreeSet<&'a str>, bool) {
    if let Some(ownership) = admission.membership.get(path) {
        return (
            owners(ownership).into_iter().collect(),
            matches!(ownership, ReviewPathOwnership::Owned(_)),
        );
    }
    let mut candidates = BTreeSet::new();
    let mut matched = false;
    let mut exact = true;
    for edge in
        reader_edges(admission, index, path).filter(|edge| line.is_none() || edge.line == line)
    {
        matched = true;
        match admission.membership.get(&edge.contract) {
            Some(ownership) => {
                exact &= matches!(ownership, ReviewPathOwnership::Owned(_));
                candidates.extend(owners(ownership));
            }
            None => exact = false,
        }
    }
    (candidates, matched && exact)
}

/// Return all possible owners in a scope, widening unknown paths to the requested range.
fn affected<'a>(admission: &'a Admission, index: usize, part: &ReviewPart) -> BTreeSet<&'a str> {
    let mut result = BTreeSet::new();
    for path in &part.paths {
        result.extend(candidates(admission, index, path, None).0);
    }
    if result.is_empty()
        || part.paths.iter().any(|path| {
            matches!(
                admission.membership.get(path),
                Some(ReviewPathOwnership::Ambiguous {
                    unattributed: true,
                    ..
                })
            )
        })
    {
        result.extend(admission.bindings.keys().map(String::as_str));
    }
    result
}

/// The readings of a cited path that name a measured file or a pinned reader, else the path itself.
fn readings(admission: &Admission, part: &ReviewPart, finding: &Finding) -> Vec<String> {
    let known: Vec<String> = std::iter::once(&finding.path)
        .chain(&finding.also)
        .filter(|path| {
            admission.membership.contains_key(*path)
                || part.paths.contains(*path)
                || admission
                    .integration
                    .values()
                    .flatten()
                    .any(|edge| edge.reader.as_ref() == Some(*path))
        })
        .cloned()
        .collect();
    if known.is_empty() {
        vec![finding.path.clone()]
    } else {
        known
    }
}

/// Cited findings that name their exact owners.
type Dissent = Vec<(Finding, BTreeSet<String>)>;

/// Keep unresolvable dissent as a hold for its candidates and never derive a guessed negative.
/// The last value is whether the answer still passes once its findings are counted.
pub(super) fn attribution(
    admission: &Admission,
    index: usize,
    manifest: &ReviewManifest,
    answer: &str,
    verdict: &Value,
) -> (Dissent, BTreeSet<String>, bool) {
    let part = &manifest.parts[index];
    let mut findings = Vec::new();
    let mut holds = BTreeSet::new();
    let mut blocking = false;
    for report in reported(answer) {
        blocking |= report.blocks();
        let Reported::Cited(mut finding) = report else {
            holds.extend(
                affected(admission, index, part)
                    .into_iter()
                    .map(str::to_owned),
            );
            continue;
        };
        // Every reading of the path that names a file of the range is possible; none is guessed.
        let readings = readings(admission, part, &finding);
        let mut targets = BTreeSet::new();
        let (mut exact, mut in_scope) = (true, true);
        for path in &readings {
            let (mut owners, owned) = candidates(admission, index, path, Some(finding.line));
            let inside = part.paths.contains(path);
            if !inside || owners.is_empty() {
                owners.extend(affected(admission, index, part));
            }
            targets.extend(owners.into_iter().map(str::to_owned));
            exact &= owned;
            in_scope &= inside;
        }
        finding.path.clone_from(&readings[0]);
        if !in_scope || !exact || targets.len() != 1 {
            if finding.severity != "LOW" {
                holds.extend(targets.iter().cloned());
            }
        } else {
            findings.push((finding, targets));
        }
    }
    let passed = verdict == "PASS" && !blocking;
    if verdict != "PASS" && !blocking {
        holds.extend(
            affected(admission, index, part)
                .into_iter()
                .map(str::to_owned),
        );
    }
    (findings, holds, passed)
}

/// Compile each independently proven item request without dropping unrelated decisions.
pub(super) fn requests_for(
    admission: &Admission,
    manifest: &ReviewManifest,
    votes: &[Vote],
    (required, open): (usize, bool),
    manifest_digest: &str,
    membership_digest: &str,
    roster_digest: &str,
) -> Result<(Vec<Value>, BTreeMap<String, &'static str>), String> {
    // One result per family and part: an attempt that blocks outlasts the family's passes there.
    let blocked: BTreeSet<_> = votes
        .iter()
        .filter(|vote| !vote.pass)
        .map(|vote| (vote.family.as_str(), vote.index))
        .collect();
    let mut requests = Vec::new();
    let mut holds: BTreeMap<_, _> = admission
        .unmatched
        .iter()
        .map(|item| (item.clone(), "item_ownership_missing"))
        .collect();
    for binding in admission.bindings.values() {
        let key = binding.key.as_str();
        if votes.iter().any(|vote| vote.holds.contains(key))
            || admission.membership.values().any(|owner| {
                matches!(owner, ReviewPathOwnership::Ambiguous { candidates, unattributed }
                    if *unattributed || candidates.contains(key))
            })
        {
            holds.insert(binding.key.clone(), "ownership_or_dissent_unresolved");
            continue;
        }
        let applicable: BTreeSet<_> = manifest
            .parts
            .iter()
            .enumerate()
            .filter(|(index, part)| affected(admission, *index, part).contains(key))
            .map(|(index, _)| index)
            .collect();
        let has_dissent = |vote: &Vote| {
            vote.findings
                .iter()
                .any(|(finding, owners)| finding.severity != "LOW" && owners.contains(key))
        };
        if votes
            .iter()
            .any(|vote| has_dissent(vote) && !applicable.contains(&vote.index))
        {
            holds.insert(binding.key.clone(), "ownership_or_dissent_unresolved");
            continue;
        }
        let negative = votes.iter().any(has_dissent);
        if open && !negative {
            holds.insert(binding.key.clone(), "review_pending");
            continue;
        }
        let mut by_family = BTreeMap::<&str, Vec<&Vote>>::new();
        let mut coverage = BTreeMap::<usize, BTreeSet<&str>>::new();
        for vote in votes.iter().filter(|vote| applicable.contains(&vote.index)) {
            // A block names only the runs that block, so a later pass cannot change it. A PASS
            // takes only runs that still pass with their findings counted.
            let counts = if negative {
                has_dissent(vote)
            } else {
                !blocked.contains(&(vote.family.as_str(), vote.index))
            };
            if counts {
                by_family.entry(&vote.family).or_default().push(vote);
                coverage.entry(vote.index).or_default().insert(&vote.family);
            }
        }
        // The minimum of families guards a PASS only: a block from any one of them goes out.
        if !negative
            && (by_family.len() < required
                || !applicable.iter().all(|index| {
                    coverage
                        .get(index)
                        .is_some_and(|families| families.len() >= required)
                }))
        {
            holds.insert(binding.key.clone(), "insufficient_item_coverage");
            continue;
        }
        let families = by_family
            .into_iter()
            .map(|(family, votes)| family_row(family, votes, binding))
            .collect::<Result<Vec<_>, _>>()?;
        let Some(families) = families.into_iter().collect::<Option<Vec<_>>>() else {
            holds.insert(binding.key.clone(), "item_findings_exceed_wire_limits");
            continue;
        };
        requests.push(json!({"version":1,"key":binding.key,"head":binding.head,"epoch":binding.epoch,
            "round":binding.round,"manifest_digest":manifest_digest,"membership_digest":membership_digest,
            "roster_digest":roster_digest,"families":families}));
    }
    Ok((requests, holds))
}

/// Record a family's real contributing runs and findings scoped to the target item.
fn family_row(
    family: &str,
    mut votes: Vec<&Vote>,
    binding: &Binding,
) -> Result<Option<Value>, String> {
    use pg_worker_core::review_split::{MAX_PART_FINDINGS, MAX_PART_FINDING_DESCRIPTION};
    votes.sort_by(|a, b| a.run.cmp(&b.run));
    let findings: Vec<_> = votes
        .iter()
        .flat_map(|vote| &vote.findings)
        .filter(|(_, owners)| owners.contains(&binding.key))
        .map(|(finding, _)| finding)
        .collect();
    if findings.len() > MAX_PART_FINDINGS
        || findings
            .iter()
            .any(|finding| finding.description.len() > MAX_PART_FINDING_DESCRIPTION)
    {
        return Ok(None);
    }
    let negative = findings.iter().any(|finding| finding.severity != "LOW");
    let source_ids: Vec<_> = votes.iter().map(|vote| &vote.run).collect();
    let source_proofs: Vec<_> = votes
        .iter()
        .map(|vote| {
            json!({
                "run_id":vote.run,"attempt_id":vote.attempt,"record_digest":vote.record_digest,
                "delivery_digest":vote.delivery_digest
            })
        })
        .collect();
    Ok(Some(
        json!({"family":family,"verdict":if negative {"REQUEST_CHANGES"} else {"PASS"},
        "findings_digest":hash(&findings)?,"findings":findings,
        "delivery_id":part_delivery_id(&binding.key,binding.epoch,binding.round,&binding.head,family),
        "source_run_ids":source_ids,"source_proofs":source_proofs}),
    ))
}

#[cfg(test)]
#[path = "review_part_credit_attribution_tests.rs"]
mod tests;
