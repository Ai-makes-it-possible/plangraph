//! Validate coverage of the exact reviewed range, using the shared writer-family rules.
use crate::close_proof::source::Source;
use pg_worker_core::{run::chain_record::Vote, writer_families};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn covers(source: &Source<'_>, vote: &Vote, reviewed_head: &str) -> bool {
    if vote.exact_head != reviewed_head
        || !vote.waiting.is_empty()
        || !source.contains(&vote.basis, reviewed_head)
    {
        return false;
    }
    let commits = match source.git(&["rev-list", &format!("{}..{reviewed_head}", vote.basis)]) {
        Ok(commits) => commits,
        Err(_) => return false,
    };
    let mut coverage: BTreeMap<_, BTreeSet<_>> =
        commits.lines().map(|sha| (sha, BTreeSet::new())).collect();
    if coverage.is_empty() {
        return false;
    }
    let seats: Vec<_> = vote
        .seats
        .iter()
        .filter(|seat| {
            seat.high == 0
                && seat.med == 0
                && (seat.verdict.eq_ignore_ascii_case("pass")
                    || seat.verdict.eq_ignore_ascii_case("accept"))
        })
        .collect();
    if seats.is_empty() {
        return false;
    }
    let python = || writer_families::python_command(None);
    let names = seats
        .iter()
        .map(|seat| seat.family.clone())
        .collect::<Vec<_>>();
    let Ok(families) = writer_families::keeper_family_table(&names, &python) else {
        return false;
    };
    for seat in seats {
        let Some(family) = families
            .canonical
            .get(&seat.family)
            .filter(|family| families.registered.contains(*family))
        else {
            return false;
        };
        if !source.contains(&seat.from, &seat.to) || !source.contains(&seat.to, reviewed_head) {
            return false;
        }
        let Ok(range) = source.git(&["rev-list", &format!("{}..{}", seat.from, seat.to)]) else {
            return false;
        };
        for sha in range.lines() {
            let Some(seats) = coverage.get_mut(sha) else {
                return false;
            };
            seats.insert(family);
        }
    }
    let Ok(writers) =
        writer_families::commit_families(source.repo, &vote.basis, reviewed_head, &[], &python)
    else {
        return false;
    };
    let known: BTreeSet<_> = writers
        .per_commit
        .iter()
        .flat_map(|(_, families)| families.iter())
        .collect();
    writers.per_commit.len() == coverage.len()
        && writers.per_commit.iter().all(|(sha, authors)| {
            coverage.get(sha.as_str()).is_some_and(|seats| {
                seats.iter().any(|family| {
                    if authors.is_empty() {
                        !known.contains(family)
                    } else {
                        !authors.contains(*family)
                    }
                })
            })
        })
}
