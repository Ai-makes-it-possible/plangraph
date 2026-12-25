//! Read the sources of one tick and the facts of each open pull request.
use super::{
    git,
    judge::{Facts, Listed, LostTest},
    state::Receipts,
    votes::{self, Records},
    Ctx, World,
};
use crate::{
    land::main_state::{self, Answer, State},
    oversight::checks::ready,
    pull_requests::{self, listing},
};
use pg_worker_core::{ci_docs_only, gate_path_tables, writer_families};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

/// The sources the whole tick needs. When one cannot be read, nothing is queued or judged.
pub(super) struct Sources {
    pub receipts: Receipts,
    pub pulls: Vec<listing::Pull>,
    pub queue: BTreeSet<u64>,
    required: ready::Required,
    pub known: BTreeSet<String>,
    records: Records,
    pub main: Answer,
    gate_paths: regex::RegexSet,
}

/// Keep the value of a readable source and name an unreadable one.
fn source<T>(
    unread: &mut Vec<String>,
    home: &Path,
    name: &str,
    read: Result<T, String>,
) -> Option<T> {
    read.map_err(|error| {
        let error = pull_requests::public(&error, home);
        eprintln!("land-queue: unreadable {name}: {error}");
        unread.push(name.to_owned());
    })
    .ok()
}

/// Read every source, or name each one that cannot be read.
pub(super) fn sources(ctx: &Ctx<'_>, world: &mut World<'_>) -> Result<Sources, Vec<String>> {
    let mut unread = Vec::new();
    let receipts = source(
        &mut unread,
        ctx.home,
        "queued-json",
        Receipts::read(&super::state::dir(ctx.home)),
    );
    let pulls = source(
        &mut unread,
        ctx.home,
        "pull-requests",
        listing::open_pulls(world.gh, ctx.slug),
    );
    let queue = source(
        &mut unread,
        ctx.home,
        "merge-queue",
        listing::merge_queue(world.gh, ctx.slug),
    );
    let required = source(
        &mut unread,
        ctx.home,
        "required-checks",
        ready::required_checks(world.gh),
    );
    let known = source(&mut unread, ctx.home, "keeper-items", (world.items)());
    let records = source(&mut unread, ctx.home, "run-records", votes::read(ctx.home));
    let answer = (world.main)();
    let state = match &answer.state {
        State::StateUnknown { failing_read } => Err(failing_read.clone()),
        _ => Ok(()),
    };
    let tip = source(&mut unread, ctx.home, "main-state", state)
        .and_then(|()| {
            source(
                &mut unread,
                ctx.home,
                "main-not-fetched",
                git::fetch_main(ctx.repo, &answer.tip),
            )
        })
        .map(|()| answer.tip.clone());
    let gate_paths = tip.and_then(|tip| {
        let table = git::blob(ctx.repo, &tip, "tools/ci_commit_gate.py")
            .and_then(|text| gate_path_tables::gate_paths(&text));
        source(&mut unread, ctx.home, "gate-paths", table)
    });
    match (
        receipts, pulls, queue, required, known, records, gate_paths, unread,
    ) {
        (
            Some(receipts),
            Some(mut pulls),
            Some(queue),
            Some(required),
            Some(known),
            Some(records),
            Some(gate_paths),
            unread,
        ) if unread.is_empty() => {
            // Oldest first, so a free place goes to the oldest one.
            pulls.sort_by_key(|pull| pull.rest["number"].as_u64());
            Ok(Sources {
                receipts,
                pulls,
                queue: queue.into_keys().collect(),
                required,
                known,
                records,
                main: answer,
                gate_paths,
            })
        }
        (.., unread) => Err(unread),
    }
}

/// One open pull request with what is known about it.
pub(super) struct Candidate {
    pub number: u64,
    pub head: String,
    pub listed: Listed,
    /// The facts, or what of this one pull request cannot be read.
    pub facts: Result<Facts, String>,
}

/// What the first pass read of one head, before the family names are resolved.
struct Read {
    range: git::Range,
    approval: BTreeSet<String>,
}

/// Read the range and the stored approval of one head.
fn read_head(ctx: &Ctx<'_>, sources: &Sources, number: u64, head: &str) -> Result<Read, String> {
    if sources.records.damaged.contains(head) {
        return Err("a damaged run record names this head".into());
    }
    let tip = &sources.main.tip;
    let range = git::range(ctx.repo, number, tip, head)?;
    let approval = crate::review::gate::exact_families(ctx.repo, head, tip).unwrap_or_default();
    Ok(Read { range, approval })
}

/// Judgeable facts of one head from its range, the reviews and the checks.
fn facts(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &Sources,
    canonical: &HashMap<String, String>,
    pull: &listing::Pull,
    head: &str,
    read: Read,
) -> Result<Facts, String> {
    let Read { range, approval } = read;
    let tip = &sources.main.tip;
    let body = pull.rest["body"].as_str().unwrap_or_default();
    let reviews = sources.records.reviews.get(head).map(Vec::as_slice);
    let reviews = reviews.unwrap_or_default();
    // The writer families matter only when somebody reviewed the head.
    let votes = if reviews.is_empty() && approval.is_empty() {
        Default::default()
    } else {
        let writers =
            writer_families::writer_families(ctx.repo, &range.merge_base, head, &[], ctx.python)?;
        votes::count(
            reviews,
            &approval,
            &writers.into_iter().collect(),
            canonical,
        )
    };
    let ci_green = matches!(
        ready::gates(world.gh, head, &sources.required)?,
        ready::Gate::Green(_)
    );
    let lost_tests = crate::ci_select::lost_tests(ctx.repo, tip, head)?
        .into_iter()
        .map(|(path, name, _)| LostTest { path, name })
        .collect();
    let exception = body
        .lines()
        .any(|line| line.trim() == "EXCEPTION:main-red-fix")
        .then_some("EXCEPTION:main-red-fix");
    Ok(Facts {
        keys: pull_requests::trailer_items(&range.messages, body),
        votes,
        ci_green,
        gate_paths: range
            .paths
            .iter()
            .filter(|path| sources.gate_paths.is_match(path))
            .cloned()
            .collect(),
        lost_tests,
        main_refused: main_state::admit(&sources.main.state, exception).is_err(),
        spec_only: ci_docs_only::spec_only_paths(&range.paths),
    })
}

/// Every open pull request, oldest first. An error names a source all of them need.
pub(super) fn candidates(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &Sources,
) -> Result<Vec<Candidate>, String> {
    let reads: Vec<_> = sources
        .pulls
        .iter()
        .filter_map(|pull| {
            let number = pull.rest["number"].as_u64()?;
            let head = pull.rest["head"]["sha"].as_str()?;
            Some((pull, number, head, read_head(ctx, sources, number, head)))
        })
        .collect();
    let families: BTreeSet<String> = reads
        .iter()
        .filter_map(|(.., head, read)| Some((*head, read.as_ref().ok()?)))
        .flat_map(|(head, read)| {
            let seats = sources.records.reviews.get(head).into_iter().flatten();
            seats
                .map(|seat| seat.family.clone())
                .chain(read.approval.iter().cloned())
        })
        .collect();
    let canonical = if families.is_empty() {
        HashMap::new()
    } else {
        let names: Vec<_> = families.into_iter().collect();
        writer_families::keeper_families(&names, ctx.python)?
    };
    Ok(reads
        .into_iter()
        .map(|(pull, number, head, read)| Candidate {
            number,
            head: head.to_owned(),
            listed: Listed {
                draft: pull.rest["draft"] == true,
                parked: pull.labels.iter().any(|label| label == "parked"),
                base_is_main: pull.rest["base"]["ref"] == "main",
            },
            facts: read.and_then(|read| facts(ctx, world, sources, &canonical, pull, head, read)),
        })
        .collect())
}

/// The queued pull requests that hold a place of the cap. One whose paths are unknown holds one.
pub(super) fn queued_code(queue: &BTreeSet<u64>, candidates: &[Candidate]) -> BTreeSet<u64> {
    let spec_only: BTreeMap<u64, bool> = candidates
        .iter()
        .filter_map(|candidate| Some((candidate.number, candidate.facts.as_ref().ok()?.spec_only)))
        .collect();
    queue
        .iter()
        .copied()
        .filter(|number| spec_only.get(number) != Some(&true))
        .collect()
}
