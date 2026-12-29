//! Internal H8 receipt projection. The owner-only release cut attaches this reader.
use crate::keeper_policy::is_commit_id;
use pg_worker_core::{
    hosts::names::{same_host, KnownNames},
    run::chain_record::{
        self, Activation, Admission, Common, GoalAnswer, Install, Landing, LandingQueue, Outcome,
        Pick, Receipt, Step, Vote, Write,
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
#[derive(Debug, PartialEq)]
pub(super) enum Fact<T> {
    Missing,
    Unreadable,
    Waiting(String),
    Recorded(Receipt<T>),
}

impl<T> Fact<T> {
    /// Get the header of evidence whose source has been verified.
    fn header(&self) -> Option<&Common> {
        match self {
            Self::Recorded(row) => Some(&row.common),
            _ => None,
        }
    }

    /// Require the ordered roster and its revisions as well as the writer and batch binding.
    fn bind(self, identity: &Common) -> Self {
        match self.header() {
            Some(row)
                if row.batch_id != identity.batch_id
                    || row.writer_run_id != identity.writer_run_id
                    || row.repository != identity.repository
                    || row.items != identity.items =>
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

/// Obtain the required goals only from a trusted acceptance matching the roster and activation.
type Acceptance<'a> = dyn Fn(&Common, &Activation) -> Option<&'a BTreeSet<String>> + 'a;

pub(super) struct InstallEvidence<'a> {
    pub checkout: &'a Path,
    pub acceptance: &'a Acceptance<'a>,
}

impl InstallEvidence<'_> {
    /// Check literal Git ancestry in the caller's trusted repository and verify completed watches.
    fn covers(&self, merge: &str, common: &Common, entry: &Activation) -> bool {
        let bound = is_commit_id(&entry.revision)
            && (entry.revision == merge
                || crate::land::git::is_ancestor(self.checkout, merge, &entry.revision)
                    == Ok(true));
        bound
            && (common.state != "installed"
                || (entry.contains_merge_commit
                    && !entry.computer.trim().is_empty()
                    && !entry.activation.trim().is_empty()
                    && !entry.acceptance_digest.trim().is_empty()
                    && entry.watch_start <= entry.watch_end
                    && (self.acceptance)(common, entry).is_some_and(|goals| {
                        !goals.is_empty()
                            && goals
                                .iter()
                                .all(|goal| entry.answers.get(goal) == Some(&GoalAnswer::Passed))
                            && entry
                                .answers
                                .values()
                                .all(|answer| *answer == GoalAnswer::Passed)
                    })))
    }
}

/// Bracket dependent receipts with the head and both landing routes, retrying at most once.
fn consistent<P: PartialEq, R>(
    mut pins: impl FnMut() -> P,
    mut receipts: impl FnMut() -> R,
) -> (P, R, bool) {
    let mut sample = || {
        let before = pins();
        let evidence = receipts();
        let stable = before == pins();
        (before, evidence, stable)
    };
    let first = sample();
    if first.2 {
        first
    } else {
        sample()
    }
}

/// Select a verified writer run when the available receipts identify one attempt.
pub(super) fn project(
    state: &Path,
    local: &str,
    controller: &str,
    known: &KnownNames,
    repository: &str,
    install_evidence: &InstallEvidence<'_>,
) -> Projection {
    let mut projection = Projection::default();
    let controller = (!same_host(controller, local, known)).then_some(controller);
    for (run, writer) in writers(state, local, known, &mut projection.issues) {
        let author = writer.remote.then_some(writer.computer.as_str());
        let ((write, land, queue), (pick, admission, review, install, close), stable) = consistent(
            || {
                (
                    read::<Write>(state, &run, author, known),
                    read::<Landing>(state, &run, author, known),
                    read::<QueueInput>(state, &run, controller, known),
                )
            },
            || {
                (
                    read::<Pick>(state, &run, author, known),
                    read::<Admission>(state, &run, author, known),
                    read::<Vote>(state, &run, author, known),
                    read::<Install>(state, &run, author, known),
                    read::<Outcome>(state, &run, controller, known),
                )
            },
        );
        let admission = match admission {
            Fact::Recorded(row) if !same_host(&row.detail.computer, &writer.computer, known) => {
                Fact::Unreadable
            }
            fact => fact,
        };
        let headers = [
            admission.header(),
            write.header(),
            pick.header(),
            review.header(),
            land.header(),
            queue.header(),
            install.header(),
            close.header(),
        ];
        let Some(identity) = headers.into_iter().flatten().next().cloned() else {
            projection.issues.push(Issue::Unidentified(run));
            continue;
        };
        if !identity.repository.eq_ignore_ascii_case(repository) {
            continue;
        }
        let write = if stable {
            write
                .bind(&identity)
                .requiring("Write proof is incomplete.", |row| {
                    is_commit_id(&row.detail.head)
                        && (row.common.state != "checked"
                            || !row.detail.check_stamp.trim().is_empty())
                })
        } else {
            Fact::Waiting("Write or landing changed during receipt reads.".into())
        };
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
                commit.is_some_and(|merge| {
                    !row.detail.entries.is_empty()
                        && row
                            .detail
                            .entries
                            .iter()
                            .all(|entry| install_evidence.covers(merge, &row.common, entry))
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
    let handoff = match &writer {
        Fact::Recorded(row) if Some(row.detail.reviewed_head.as_str()) == head => {
            Some(row.detail.number)
        }
        _ => None,
    };
    let has_queue = !matches!(queue, Fact::Missing);
    let row = match queue {
        Fact::Recorded(Receipt {
            common,
            detail: QueueInput(detail),
        }) if Some(detail.landing.reviewed_head.as_str()) == head
            && handoff.is_none_or(|number| number == detail.landing.number) =>
        {
            Receipt { common, detail }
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
            _ if has_queue => {
                return Fact::Waiting(
                    "Current queue proof is pending because it is unavailable or incomplete."
                        .into(),
                )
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
