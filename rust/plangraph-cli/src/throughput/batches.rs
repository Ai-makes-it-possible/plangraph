//! Internal H8 receipt projection. The owner-only release cut attaches this reader.
use crate::keeper_policy::is_commit_id;
use pg_worker_core::{
    hosts::names::{same_host, KnownNames},
    run::chain_record::{
        self, Admission, Common, GoalAnswer, Install, Landing, LandingQueue, Outcome, Pick,
        Receipt, Step, Vote, Write,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[path = "batches_sources.rs"]
mod sources;
pub(super) use sources::Issue;
use sources::{read, writers};

/// Recorded evidence retains the producer's state. Waiting carries a projection explanation.
#[derive(Debug)]
pub(super) enum Fact<T> {
    Missing,
    Unreadable,
    Waiting(String),
    Recorded(Receipt<T>),
}

impl<T> Fact<T> {
    /// Get the header of evidence whose source has been verified.
    fn header(&self) -> Result<Option<&Common>, ()> {
        match self {
            Self::Recorded(row) => Ok(Some(&row.common)),
            Self::Unreadable => Err(()),
            _ => Ok(None),
        }
    }

    /// Bind a receipt to the selected batch roster before it supplies any proof.
    fn bind(self, identity: &Common) -> Self {
        match self.header() {
            Ok(Some(row))
                if (row.batch_id.as_str(), row.repository.as_str())
                    != (identity.batch_id.as_str(), identity.repository.as_str())
                    || !row
                        .items
                        .iter()
                        .map(|item| &item.key)
                        .eq(identity.items.iter().map(|item| &item.key)) =>
            {
                Self::Unreadable
            }
            _ => self,
        }
    }

    /// Withhold mismatched proof while preserving missing and unreadable facts.
    fn requiring(self, reason: &str, check: impl FnOnce(&Receipt<T>) -> bool) -> Self {
        match self {
            Self::Recorded(ref row) if !check(row) => Self::Waiting(reason.into()),
            _ => self,
        }
    }
}

#[derive(Debug)]
pub(super) struct Attempt {
    pub run: String,
    pub computer: String,
    pub items: Vec<String>,
    pub pick: Fact<Pick>,
    pub admission: Fact<Admission>,
    pub write: Fact<Write>,
    pub review: Fact<Vote>,
    pub land: Fact<Landing>,
    pub install: Fact<Install>,
    pub close: Fact<Outcome>,
}

pub(super) enum Selection {
    Selected(Box<Attempt>),
    Ambiguous(BTreeSet<String>),
}

#[derive(Default)]
pub(super) struct Projection {
    pub batches: BTreeMap<String, Selection>,
    pub issues: Vec<Issue>,
}

/// Select a verified writer run when the available receipts identify one attempt.
pub(super) fn project(
    state: &Path,
    local: &str,
    controller: &str,
    known: &KnownNames,
    repository: &str,
) -> Projection {
    let mut projection = Projection::default();
    let controller = (!same_host(controller, local, known)).then_some(controller);
    for (run, writer) in writers(state, local, known, &mut projection.issues) {
        let author = writer.remote.then_some(writer.computer.as_str());
        let pick = read::<Pick>(state, &run, author, known);
        let admission = match read::<Admission>(state, &run, author, known) {
            Fact::Recorded(row) if !same_host(&row.detail.computer, &writer.computer, known) => {
                Fact::Unreadable
            }
            fact => fact,
        };
        let write = read::<Write>(state, &run, author, known);
        let review = read::<Vote>(state, &run, author, known);
        let land = read::<Landing>(state, &run, author, known);
        let queue = read::<QueueInput>(state, &run, controller, known);
        let install = read::<Install>(state, &run, author, known);
        let close = read::<Outcome>(state, &run, controller, known);
        let headers = [
            pick.header(),
            admission.header(),
            write.header(),
            review.header(),
            land.header(),
            queue.header(),
            install.header(),
            close.header(),
        ];
        let Some(identity) = headers
            .iter()
            .find_map(|header| header.ok().flatten())
            .cloned()
        else {
            if author.is_some() || headers.contains(&Err(())) {
                projection.issues.push(Issue::Unidentified(run));
            }
            continue;
        };
        if !identity.repository.eq_ignore_ascii_case(repository) {
            continue;
        }
        let write = write
            .bind(&identity)
            .requiring("Write proof is incomplete.", |row| {
                is_commit_id(&row.detail.head)
                    && (row.common.state != "checked" || !row.detail.check_stamp.trim().is_empty())
            });
        let head = match &write {
            Fact::Recorded(row) => Some(row.detail.head.as_str()),
            _ => None,
        };
        let review = review.bind(&identity).requiring(
            "Review proof for the current head is pending.",
            |row| {
                let vote = &row.detail;
                let supported = vote.seats.iter().all(|seat| {
                    let verdict = seat.verdict.as_str();
                    seat.high == 0
                        && is_commit_id(&seat.from)
                        && is_commit_id(&seat.through)
                        && (verdict.eq_ignore_ascii_case("accept")
                            || verdict.eq_ignore_ascii_case("pass"))
                });
                let reaches_head = vote.seats.iter().any(|seat| seat.through == vote.head);
                let accepted = vote.waiting.is_empty() && reaches_head && supported;
                Some(vote.head.as_str()) == head && (row.common.state != "accepted" || accepted)
            },
        );
        let land = landing(land.bind(&identity), queue.bind(&identity), head);
        let commit = match &land {
            Fact::Recorded(row) if row.common.state == "merged" => {
                row.detail.merge_commit.as_deref()
            }
            _ => None,
        };
        let install = install.bind(&identity).requiring(
            "Install proof for the selected merge is pending.",
            |row| {
                !row.detail.entries.is_empty()
                    && row.detail.entries.iter().all(|entry| {
                        Some(entry.revision.as_str()) == commit
                            && (row.common.state != "installed"
                                || (entry.contains_merge_commit
                                    && entry.watch_start <= entry.watch_end
                                    && entry
                                        .answers
                                        .values()
                                        .all(|answer| *answer == GoalAnswer::Passed)))
                    })
            },
        );
        let reference = commit
            .map(|commit| format!("https://github.com/{}/commit/{commit}", identity.repository));
        let close = close.bind(&identity).requiring(
            "Close proof for the selected merge is pending.",
            |row| {
                !row.detail.proofs.is_empty()
                    && row.detail.proofs.values().all(|proof| {
                        Some(proof.reference.as_str()) == reference.as_deref()
                            && !proof.line.trim().is_empty()
                    })
                    && (row.common.state != "done" || row.detail.missing_goals.is_empty())
            },
        );
        let items = identity.items.iter().map(|item| item.key.clone());
        match projection.batches.entry(identity.batch_id.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Selection::Selected(Box::new(Attempt {
                    run,
                    computer: writer.computer,
                    items: items.collect(),
                    pick: pick.bind(&identity),
                    admission: admission.bind(&identity),
                    write,
                    review,
                    land,
                    install,
                    close,
                })));
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => match entry.get_mut() {
                Selection::Selected(previous) => {
                    let roster = previous.items.iter().cloned().chain(items).collect();
                    entry.insert(Selection::Ambiguous(roster));
                }
                Selection::Ambiguous(roster) => roster.extend(items),
            },
        }
    }
    projection
}

/// Keep a typed queue header when only its final merge proof is incomplete.
#[derive(serde::Deserialize, serde::Serialize, PartialEq)]
#[serde(transparent)]
struct QueueInput(LandingQueue);

impl Step for QueueInput {
    const FILE: &'static str = LandingQueue::FILE;
    const GOOD: &'static [&'static str] = LandingQueue::GOOD;

    /// Final merge validation belongs to the projection's shared landing decision.
    fn valid(&self, common: &Common) -> bool {
        self.0.landing.valid(common)
    }
}

/// Prefer controller evidence for the same handoff, and require the canonical merge proof on both routes.
fn landing(writer: Fact<Landing>, queue: Fact<QueueInput>, head: Option<&str>) -> Fact<Landing> {
    let row = match queue {
        Fact::Recorded(Receipt {
            common,
            detail: QueueInput(detail),
        }) => {
            if let Fact::Recorded(handoff) = &writer {
                if Some(handoff.detail.reviewed_head.as_str()) == head
                    && handoff.detail.number != detail.landing.number
                {
                    return Fact::Waiting("The queue receipt and writer handoff disagree.".into());
                }
            }
            Receipt { common, detail }
        }
        Fact::Unreadable => {
            return Fact::Waiting(
                "The queue receipt is unreadable or has incomplete merge proof.".into(),
            )
        }
        _ => match writer {
            Fact::Recorded(row) => Receipt {
                common: row.common,
                detail: LandingQueue {
                    landing: row.detail,
                },
            },
            Fact::Unreadable => {
                return Fact::Waiting("The writer landing receipt is unreadable.".into())
            }
            _ => return Fact::Missing,
        },
    };
    if Some(row.detail.landing.reviewed_head.as_str()) != head || !row.detail.valid(&row.common) {
        return Fact::Waiting("Complete landing proof for the current head is pending.".into());
    }
    Fact::Recorded(Receipt {
        common: row.common,
        detail: row.detail.landing,
    })
}

#[cfg(test)]
#[path = "batches_tests.rs"]
mod tests;
