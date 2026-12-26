//! Attribute witnessed findings to measured item scopes.
use super::*;
use pg_worker_core::{review_split::ReviewPart, review_text::finding_head};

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

/// Normalize the severity header without stripping punctuation from its actual payload.
fn finding_payload(line: &str) -> Option<(&str, &str, bool)> {
    let (severity, payload) = finding_head(line)?;
    if !matches!(severity, "HIGH" | "MED" | "LOW") {
        return None;
    }
    let before = &line[..line.len() - payload.len() - severity.len()];
    let payload = payload.strip_prefix(':').unwrap_or(payload);
    let payload = [
        ("**", "**"),
        ("__", "__"),
        ("*", "*"),
        ("_", "_"),
        ("[", "]"),
    ]
    .into_iter()
    .find(|(open, _)| before.ends_with(open))
    .and_then(|(_, close)| payload.strip_prefix(close))
    .unwrap_or(payload);
    let payload = payload.strip_prefix(':').unwrap_or(payload).trim_start();
    Some((severity, payload, before.contains("FINDING:")))
}

/// Recognize a path by its structure rather than ordinary prose punctuation.
fn path_like(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.contains('/')
        || name.rsplit_once('.').is_some_and(|(stem, extension)| {
            !stem.is_empty()
                && !extension.is_empty()
                && extension
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

/// Read an actual path/line citation. Ambiguous multiword prose needs a markup or scope cue.
fn finding(line: &str, is_scoped_path: impl Fn(&str) -> bool) -> Option<Finding> {
    let (severity, payload, explicit) = finding_payload(line)?;
    let (path, line, description) = payload.match_indices(':').find_map(|(offset, _)| {
        let (number, description) = payload[offset + 1..].split_once(char::is_whitespace)?;
        let number: u64 = number.trim_end_matches('`').parse().ok()?;
        let raw = &payload[..offset];
        let path = raw.trim_matches('`');
        if path.contains(char::is_whitespace)
            && !explicit
            && !raw.starts_with('`')
            && !is_scoped_path(path)
        {
            return None;
        }
        Some((path, number, description))
    })?;
    let description = description
        .trim()
        .strip_prefix("- ")
        .unwrap_or(description.trim());
    (line > 0 && !description.is_empty() && pg_worker_core::review_split::valid_diff_path(path))
        .then(|| Finding {
            severity: severity.into(),
            path: path.into(),
            line,
            description: description.into(),
        })
}

/// Recognize malformed finding lines without treating ordinary severity prose as dissent.
fn malformed_blocking(line: &str) -> bool {
    let Some(("HIGH" | "MED", payload, explicit)) = finding_payload(line) else {
        return false;
    };
    explicit
        || payload.starts_with('`')
        || payload
            .split_whitespace()
            .next()
            .is_some_and(|word| path_like(word.split(':').next().unwrap_or(word)))
}

/// Keep unresolvable dissent as a hold for its candidates and never derive a guessed negative.
pub(super) fn attribution(
    admission: &Admission,
    index: usize,
    part: &ReviewPart,
    answer: &str,
    verdict: &Value,
) -> (Vec<(Finding, BTreeSet<String>)>, BTreeSet<String>) {
    let mut findings = Vec::new();
    let mut holds = BTreeSet::new();
    let mut blocking = false;
    for line in unquoted_lines(answer) {
        let Some(finding) = finding(line, |path| {
            part.paths.iter().any(|scope| scope == path)
                || admission.membership.contains_key(path)
                || reader_edges(admission, index, path).next().is_some()
        }) else {
            if malformed_blocking(line) {
                blocking = true;
                holds.extend(
                    affected(admission, index, part)
                        .into_iter()
                        .map(str::to_owned),
                );
            }
            continue;
        };
        let is_blocking = finding.severity != "LOW";
        blocking |= is_blocking;
        let (mut candidates, exact) =
            candidates(admission, index, &finding.path, Some(finding.line));
        // An unchanged reader is no path of the part; its pinned edge puts it in scope.
        let in_scope = part.paths.contains(&finding.path)
            || reader_edges(admission, index, &finding.path)
                .next()
                .is_some();
        if !in_scope || candidates.is_empty() {
            candidates.extend(affected(admission, index, part));
        }
        let targets: BTreeSet<_> = candidates.into_iter().map(str::to_owned).collect();
        if !in_scope || !exact || targets.len() != 1 || (is_blocking && verdict == "PASS") {
            if is_blocking {
                holds.extend(targets.iter().cloned());
            }
        } else {
            findings.push((finding, targets));
        }
    }
    if verdict != "PASS" && !blocking {
        holds.extend(
            affected(admission, index, part)
                .into_iter()
                .map(str::to_owned),
        );
    }
    (findings, holds)
}

/// Compile each independently proven item request without dropping unrelated decisions.
pub(super) fn requests_for(
    admission: &Admission,
    manifest: &ReviewManifest,
    votes: &[Vote],
    manifest_digest: &str,
    membership_digest: &str,
    roster_digest: &str,
) -> Result<(Vec<Value>, BTreeMap<String, &'static str>), String> {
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
        let mut by_family = BTreeMap::<&str, Vec<&Vote>>::new();
        let mut coverage = BTreeMap::<usize, BTreeSet<&str>>::new();
        for vote in votes.iter().filter(|vote| applicable.contains(&vote.index)) {
            // A dissent-only run for another item cannot be used as a PASS source.
            if vote.outcome["verdict"] == "PASS" || has_dissent(vote) {
                by_family.entry(&vote.family).or_default().push(vote);
                coverage.entry(vote.index).or_default().insert(&vote.family);
            }
        }
        if by_family.len() < REQUIRED_SEATS
            || (!negative
                && !applicable.iter().all(|index| {
                    coverage
                        .get(index)
                        .is_some_and(|families| families.len() >= REQUIRED_SEATS)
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
