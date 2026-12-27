//! Validate coverage of the exact reviewed range, using the shared writer-family rules.
use crate::close_proof::source::Source;
use crate::deploy_manifest::stamp::object_id;
use pg_worker_core::{
    run::{chain_record::Vote, record::valid_run_id},
    writer_families,
};
use std::collections::{BTreeMap, BTreeSet};

/// Verify complete other-family coverage of a landing's pinned commit range.
pub(super) fn covers(source: &Source<'_>, vote: &Vote, reviewed_head: &str) -> bool {
    let Some(basis) = vote.basis.as_str().filter(|basis| object_id(basis)) else {
        return false;
    };
    if vote.head != reviewed_head
        || !object_id(reviewed_head)
        || !vote.waiting.is_empty()
        || vote.seats.iter().any(|seat| {
            !valid_run_id(&seat.run_id) || !object_id(&seat.from) || !object_id(&seat.through)
        })
        || !source.contains(basis, reviewed_head)
    {
        return false;
    }
    let commits = match source.git(&["rev-list", &format!("{basis}..{reviewed_head}")]) {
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
        .map(|seat| seat.served_family.clone())
        .collect::<Vec<_>>();
    let Ok(families) = writer_families::keeper_family_table(&names, &python) else {
        return false;
    };
    for seat in seats {
        let Some(family) = families
            .canonical
            .get(&seat.served_family)
            .filter(|family| families.registered.contains(*family))
        else {
            return false;
        };
        if !source.contains(&seat.from, &seat.through)
            || !source.contains(&seat.through, reviewed_head)
        {
            return false;
        }
        let Ok(range) = source.git(&["rev-list", &format!("{}..{}", seat.from, seat.through)])
        else {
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
        writer_families::commit_families(source.repo, basis, reviewed_head, &[], &python)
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
