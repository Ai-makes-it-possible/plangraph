//! Read the sources of one tick and the facts of each open pull request.
use super::{
    batch_votes,
    checks::{self, Answers, Check},
    git,
    judge::{Facts, Listed, LostTest, Work},
    pace, parts,
    state::Receipts,
    votes::{self, Records},
    Ctx, Items, World,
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
    /// The numbers in the merge queue, each with its head commit once GitHub built one.
    pub queue: BTreeMap<u64, Option<String>>,
    /// The answers of earlier ticks that are still young.
    pub checks: checks::Cache,
    required: ready::Required,
    pub known: Items,
    records: Records,
    batch: batch_votes::Index,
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
        listing::merge_queue_heads(world.gh, ctx.slug),
    );
    let required = source(
        &mut unread,
        ctx.home,
        "required-checks",
        ready::required_checks(world.gh),
    );
    let known = source(&mut unread, ctx.home, "keeper-items", (world.items)());
    let records = source(&mut unread, ctx.home, "run-records", votes::read(ctx.home));
    let order = source(&mut unread, ctx.home, "order-file", pace::order(ctx.home));
    let batch = source(&mut unread, ctx.home, "batch-votes", batch_votes::read(ctx));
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
        receipts, pulls, queue, required, known, records, order, batch, gate_paths, unread,
    ) {
        (
            Some(receipts),
            Some(mut pulls),
            Some(queue),
            Some(required),
            Some(known),
            Some(records),
            Some(order),
            Some(batch),
            Some(gate_paths),
            unread,
        ) if unread.is_empty() => {
            // The order file first, then oldest first, so a free place goes to the oldest one.
            pulls.sort_by_key(|pull| {
                let number = pull.rest["number"].as_u64().unwrap_or_default();
                let branch = pull.rest["head"]["ref"].as_str().unwrap_or_default();
                (pace::place(&order, number, branch), number)
            });
            Ok(Sources {
                receipts,
                pulls,
                queue,
                checks: checks::Cache::read(&super::state::dir(ctx.home), ctx.now, ctx.repo),
                required,
                known,
                records,
                batch,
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

/// What the first pass read of one head: the pull request's own or a part's.
struct Read {
    head: String,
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
    Ok(Read {
        head: head.to_owned(),
        range,
        approval,
    })
}

/// A pull request's head with the parts it joins.
fn read_pull(
    ctx: &Ctx<'_>,
    sources: &Sources,
    number: u64,
    head: &str,
) -> Result<(Read, Vec<Read>), String> {
    let own = read_head(ctx, sources, number, head)?;
    let parts = parts::heads(ctx.repo, &sources.main.tip, head)?
        .iter()
        .map(|part| read_head(ctx, sources, number, part))
        .collect::<Result<_, _>>()?;
    Ok((own, parts))
}

impl Read {
    /// The writer families matter only when somebody reviewed the head.
    fn reviewed(&self, records: &Records) -> bool {
        records.reviews.contains_key(&self.head) || !self.approval.is_empty()
    }

    fn check<'a>(&'a self, kind: &'static str) -> Check<'a> {
        Check {
            kind,
            base: &self.range.merge_base,
            head: &self.head,
        }
    }
}

/// What a vote has to cover for one head, from its range, the reviews and the local checks.
fn work(
    sources: &Sources,
    canonical: &HashMap<String, String>,
    answers: &Answers,
    read: &Read,
    body: &str,
) -> Result<Work, String> {
    let reviews = sources.records.reviews.get(&read.head);
    let votes = if read.reviewed(&sources.records) {
        let writers: BTreeSet<String> = answers.get(read.check("writers"))?;
        let reviews = reviews.map(Vec::as_slice).unwrap_or_default();
        votes::count(reviews, &read.approval, &writers, canonical)
    } else {
        Default::default()
    };
    let lost: Vec<(String, String)> = answers.get(read.check("lost"))?;
    Ok(Work {
        keys: pull_requests::trailer_items(&read.range.messages, body),
        votes,
        gate_paths: read
            .range
            .paths
            .iter()
            .filter(|path| sources.gate_paths.is_match(path))
            .cloned()
            .collect(),
        lost_tests: lost
            .into_iter()
            .map(|(path, name)| LostTest { path, name })
            .collect(),
        since: read.range.since,
    })
}

/// Judgeable facts of one pull request.
fn facts(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &Sources,
    canonical: &HashMap<String, String>,
    answers: &Answers,
    pull: &listing::Pull,
    (own, parts): &(Read, Vec<Read>),
) -> Result<Facts, String> {
    let body = pull.rest["body"].as_str().unwrap_or_default();
    let head = work(sources, canonical, answers, own, body)?;
    let works = parts
        .iter()
        .map(|part| work(sources, canonical, answers, part, ""))
        .collect::<Result<_, _>>()?;
    let ci_green = matches!(
        ready::gates(world.gh, &own.head, &sources.required)?,
        ready::Gate::Green(_)
    );
    let exception = body
        .lines()
        .any(|line| line.trim() == "EXCEPTION:main-red-fix")
        .then_some("EXCEPTION:main-red-fix");
    let mut facts = Facts {
        head,
        parts: works,
        ci_green,
        main_refused: main_state::admit(&sources.main.state, exception).is_err(),
        spec_only: ci_docs_only::spec_only_paths(&own.range.paths),
    };
    batch_vote(ctx, sources, answers, (own, parts), &mut facts);
    Ok(facts)
}

/// A HIGH in a mirrored review vetoes the head. Without any vote or HIGH from the ordinary
/// records, one independent batch approval of the whole range counts.
fn batch_vote(
    ctx: &Ctx<'_>,
    sources: &Sources,
    answers: &Answers,
    (own, parts): (&Read, &[Read]),
    facts: &mut Facts,
) {
    let part_heads: Vec<&str> = parts.iter().map(|part| part.head.as_str()).collect();
    if veto(&sources.batch, &own.head, &part_heads, facts) {
    } else if !facts.counting() && !facts.high() {
        let writers: Option<BTreeSet<String>> = if own.reviewed(&sources.records) {
            answers.get(own.check("writers")).ok()
        } else {
            own.check("writers")
                .run(ctx)
                .ok()
                .and_then(|value| serde_json::from_value(value).ok())
        };
        if let Some(writers) = writers {
            facts.head.votes.counting =
                sources
                    .batch
                    .approved(ctx.slug, &own.head, &own.range.merge_base, &writers);
        }
    }
}

/// A mirrored HIGH on the head or on any part of a join vetoes it. Whether one was found.
pub(super) fn veto(
    index: &batch_votes::Index,
    own: &str,
    parts: &[&str],
    facts: &mut Facts,
) -> bool {
    let mut found = false;
    if index.vetoed(own) {
        facts.head.votes.high = true;
        facts.head.votes.counting = false;
        found = true;
    }
    for (work, head) in facts.parts.iter_mut().zip(parts) {
        if index.vetoed(head) {
            work.votes.high = true;
            work.votes.counting = false;
            found = true;
        }
    }
    found
}

/// Every open pull request, in the order of the sources. An error names a source all of them need.
pub(super) fn candidates(
    ctx: &Ctx<'_>,
    world: &mut World<'_>,
    sources: &mut Sources,
) -> Result<Vec<Candidate>, String> {
    let reads: Vec<_> = sources
        .pulls
        .iter()
        .enumerate()
        .filter_map(|(at, pull)| {
            let number = pull.rest["number"].as_u64()?;
            let head = pull.rest["head"]["sha"].as_str()?;
            Some((
                at,
                number,
                head.to_owned(),
                read_pull(ctx, sources, number, head),
            ))
        })
        .collect();
    let all: Vec<&Read> = reads
        .iter()
        .filter_map(|(.., read)| read.as_ref().ok())
        .flat_map(|(own, parts)| std::iter::once(own).chain(parts))
        .collect();
    let families: BTreeSet<String> = all
        .iter()
        .flat_map(|read| {
            let seats = sources
                .records
                .reviews
                .get(&read.head)
                .into_iter()
                .flatten();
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
    let wanted = all
        .iter()
        .flat_map(|read| {
            let writers = read
                .reviewed(&sources.records)
                .then(|| read.check("writers"));
            writers.into_iter().chain([read.check("lost")])
        })
        .collect();
    let answers = Answers::resolve(ctx, &mut sources.checks, wanted);
    Ok(reads
        .into_iter()
        .map(|(at, number, head, read)| {
            let pull = &sources.pulls[at];
            Candidate {
                number,
                head,
                listed: Listed {
                    draft: pull.rest["draft"] == true,
                    parked: pull.labels.iter().any(|label| label == "parked"),
                    base_is_main: pull.rest["base"]["ref"] == "main",
                },
                facts: read
                    .and_then(|read| facts(ctx, world, sources, &canonical, &answers, pull, &read)),
            }
        })
        .collect())
}

/// The queued pull requests that hold a place of the cap. One whose paths are unknown holds one.
pub(super) fn queued_code(
    queue: &BTreeMap<u64, Option<String>>,
    candidates: &[Candidate],
) -> BTreeSet<u64> {
    let spec_only: BTreeMap<u64, bool> = candidates
        .iter()
        .filter_map(|candidate| Some((candidate.number, candidate.facts.as_ref().ok()?.spec_only)))
        .collect();
    queue
        .keys()
        .copied()
        .filter(|number| spec_only.get(number) != Some(&true))
        .collect()
}
