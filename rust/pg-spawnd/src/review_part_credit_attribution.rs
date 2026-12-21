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
    let mut exact = true;
    for edge in admission
        .integration
        .get(&index)
        .into_iter()
        .flatten()
        .filter(|edge| {
            edge.reader.as_deref() == Some(path) && (line.is_none() || edge.line == line)
        })
    {
        match admission.membership.get(&edge.contract) {
            Some(ownership) => {
                exact &= matches!(ownership, ReviewPathOwnership::Owned(_));
                candidates.extend(owners(ownership));
            }
            None => exact = false,
        }
    }
    (candidates, exact)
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

/// Read a shared finding header and an actual path/line citation.
fn finding(line: &str) -> Option<Finding> {
    let (severity, payload) = finding_head(line)?;
    if !matches!(severity, "HIGH" | "MED" | "LOW") {
        return None;
    }
    let payload = payload.trim_start_matches(|c: char| c.is_whitespace() || ":]*_`".contains(c));
    let (location, description) = payload.split_once(char::is_whitespace)?;
    let (path, number) = location.trim_matches('`').rsplit_once(':')?;
    let line: u64 = number.parse().ok()?;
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
        let Some(finding) = finding(line) else {
            continue;
        };
        let is_blocking = finding.severity != "LOW";
        blocking |= is_blocking;
        let (mut candidates, exact) =
            candidates(admission, index, &finding.path, Some(finding.line));
        let in_scope = part.paths.contains(&finding.path)
            || (!candidates.is_empty() && is_integration(part.name.as_deref()));
        if !in_scope || candidates.is_empty() {
            candidates = affected(admission, index, part);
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
        requests.push(json!({"version":1,"key":binding.key,"head":binding.head,"epoch":binding.epoch,
            "round":binding.round,"manifest_digest":manifest_digest,"membership_digest":membership_digest,
            "roster_digest":roster_digest,"families":families}));
    }
    Ok((requests, holds))
}

/// Record a family's real contributing runs and findings scoped to the target item.
fn family_row(family: &str, mut votes: Vec<&Vote>, binding: &Binding) -> Result<Value, String> {
    votes.sort_by(|a, b| a.run.cmp(&b.run));
    let findings: Vec<_> = votes
        .iter()
        .flat_map(|vote| &vote.findings)
        .filter(|(_, owners)| owners.contains(&binding.key))
        .map(|(finding, _)| finding)
        .collect();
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
    Ok(
        json!({"family":family,"verdict":if negative {"REQUEST_CHANGES"} else {"PASS"},
        "findings_digest":hash(&findings)?,"findings":findings,
        "delivery_id":part_delivery_id(&binding.key,binding.epoch,binding.round,&binding.head,family),
        "source_run_ids":source_ids,"source_proofs":source_proofs}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_findings_share_decoration_rules_and_ignore_severity_prose() {
        for line in [
            "FINDING: HIGH src/lib.rs:8 - caller still uses the old contract",
            "  - **HIGH:** `src/lib.rs:8` caller still uses the old contract",
            "2. HIGH src/lib.rs:8 caller still uses the old contract",
        ] {
            let parsed = finding(line).unwrap_or_else(|| panic!("{line}"));
            assert_eq!(parsed.path, "src/lib.rs");
            assert_eq!(parsed.line, 8);
            assert_eq!(parsed.description, "caller still uses the old contract");
        }
        assert!(finding("HIGH level description without a finding").is_none());
    }

    /// Demonstrate a rescued family, directory-scoped reader provenance and two item outcomes.
    #[test]
    fn scopes_keep_rescued_positive_and_exact_negative_independent() {
        let binding = |key: &str| Binding {
            key: key.into(),
            head: "b".repeat(40),
            epoch: 2,
            round: 3,
        };
        let manifest = ReviewManifest {
            head: "b".repeat(40),
            base: "a".repeat(40),
            criteria_digest: "fixture".into(),
            parts: [
                (Some("file-summary"), vec!["a.rs"]),
                (None, vec!["b.rs"]),
                (Some("integration"), vec!["a.rs", "reader.rs"]),
            ]
            .into_iter()
            .map(|(name, paths)| ReviewPart {
                name: name.map(str::to_owned),
                dependency_digest: String::new(),
                paths: paths.into_iter().map(str::to_owned).collect(),
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: "c".repeat(64),
            })
            .collect(),
        };
        let admission = Admission {
            unmatched: Default::default(),
            repository: "demo".into(),
            url: String::new(),
            proof_root: PathBuf::new(),
            bindings: [
                ("demo:A".into(), binding("demo:A")),
                ("demo:B".into(), binding("demo:B")),
            ]
            .into(),
            membership: [
                ("a.rs".into(), ReviewPathOwnership::Owned("demo:A".into())),
                ("b.rs".into(), ReviewPathOwnership::Owned("demo:B".into())),
            ]
            .into(),
            integration: [(
                2,
                vec![ReviewReaderEdge {
                    contract: "a.rs".into(),
                    symbol: "call".into(),
                    reader: Some("reader.rs".into()),
                    line: Some(19),
                }],
            )]
            .into(),
        };
        let votes: Vec<_> = [
            (0, "anthropic", "PASS", ""),
            (0, "muse", "PASS", ""),
            (1, "anthropic", "PASS", ""),
            (1, "deepseek", "PASS", ""),
            (
                2,
                "muse",
                "REQUEST_CHANGES",
                "FINDING: HIGH reader.rs:19 - incompatible reader",
            ),
            (2, "anthropic", "PASS", ""),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, (index, family, verdict, answer))| {
            let (findings, holds) = attribution(
                &admission,
                index,
                &manifest.parts[index],
                answer,
                &json!(verdict),
            );
            Vote {
                outcome: json!({"verdict":verdict}),
                findings,
                holds,
                family: family.into(),
                index,
                run: format!("run-fixture{n}"),
                attempt: 1,
                record_digest: "e".repeat(64),
                delivery_digest: "f".repeat(64),
            }
        })
        .collect();
        let (requests, holds) = requests_for(
            &admission,
            &manifest,
            &votes,
            "manifest",
            "membership",
            "roster",
        )
        .unwrap();
        assert!(holds.is_empty(), "{holds:?}");
        assert_eq!(requests[0]["key"], "demo:A");
        assert_eq!(requests[0]["families"][1]["verdict"], "REQUEST_CHANGES");
        assert_eq!(requests[1]["key"], "demo:B");
        assert_eq!(requests[1]["families"][1]["family"], "deepseek");
        assert!(requests[1]["families"]
            .as_array()
            .unwrap()
            .iter()
            .all(|family| family["verdict"] == "PASS"));
    }
}
