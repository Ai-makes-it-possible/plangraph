//! The landing rule (D-7658) over the facts of one head. No I/O: every refusal of one pull
//! request is listed, and a head without any may be queued.
use super::Items;
use pg_worker_core::landing_vote::{coverage, Coverage};
use pg_worker_core::review_split::unquoted_lines;
use std::collections::BTreeSet;

/// The most code pull requests the merge queue may hold (D-7449).
pub(crate) const QUEUE_CAP: usize = 3;

/// What one counting review names for a change of gates or tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sentence {
    /// The names of one `NO-CHECK-WEAKENED:` line.
    pub names: BTreeSet<String>,
    /// The item and the paths of each `PLANNED-ADDITION:` line.
    pub planned: Vec<(String, Vec<String>)>,
}

/// What the reviews of exactly one head say, outside the writer families only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Votes {
    /// A whole review without a HIGH finding counts.
    pub counting: bool,
    /// Some review of the head has a HIGH finding.
    pub high: bool,
    /// What each counting review names.
    pub sentences: Vec<Sentence>,
}

/// A Rust test the head no longer has, by its file at the merge base and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LostTest {
    pub path: String,
    pub name: String,
}

impl LostTest {
    /// Whether an attestation names this test, alone or with its file.
    fn named(&self, name: &str) -> bool {
        name == self.name
            || name
                .strip_prefix(&self.path)
                .and_then(|tail| tail.strip_prefix("::"))
                == Some(self.name.as_str())
    }
}

/// The facts the list answer alone states, so they hold also when the rest cannot be read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Listed {
    pub draft: bool,
    pub parked: bool,
    pub base_is_main: bool,
}

/// What a vote has to cover: the pull request's head or one part it joins.
#[derive(Clone, Debug, Default)]
pub(crate) struct Work {
    pub keys: Vec<String>,
    pub votes: Votes,
    pub gate_paths: Vec<String>,
    pub lost_tests: Vec<LostTest>,
    /// The time of its oldest commit; `None` when that cannot be read.
    pub since: Option<i64>,
}

impl Work {
    /// Whether it changes no gate and loses no test, or one review names all of them. A planned
    /// addition names gate paths only, for an item of this work that is older than the work.
    fn covered(&self, known: &Items) -> bool {
        let older = |item: &String| {
            let created = known.get(item).copied().flatten();
            self.keys.contains(item) && created.zip(self.since).is_some_and(|(at, work)| at < work)
        };
        (self.gate_paths.is_empty() && self.lost_tests.is_empty())
            || self.votes.sentences.iter().any(|sentence| {
                let names = &sentence.names;
                let planned = |path| {
                    let mut lines = sentence.planned.iter().filter(|(item, _)| older(item));
                    lines.any(|(_, paths)| paths.contains(path))
                };
                names.iter().all(|name| {
                    self.gate_paths.contains(name)
                        || self.lost_tests.iter().any(|test| test.named(name))
                }) && self
                    .gate_paths
                    .iter()
                    .all(|path| names.contains(path) || planned(path))
                    && self
                        .lost_tests
                        .iter()
                        .all(|test| names.iter().any(|name| test.named(name)))
            })
    }
}

/// What Git, the reviews and the checks say about one head.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    pub head: Work,
    /// The parts of a joined pull request; empty for every other one.
    pub parts: Vec<Work>,
    pub ci_green: bool,
    pub main_refused: bool,
    pub spec_only: bool,
}

impl Facts {
    /// Whether every part of a join passes `test`.
    fn each_part(&self, test: impl Fn(&Work) -> bool) -> bool {
        !self.parts.is_empty() && self.parts.iter().all(test)
    }

    fn counting(&self) -> bool {
        self.head.votes.counting || self.each_part(|part| part.votes.counting)
    }

    fn high(&self) -> bool {
        self.head.votes.high || self.parts.iter().any(|part| part.votes.high)
    }

    /// The head's own reviews cover it, or each part's reviews cover that part and the parts
    /// together account for everything the head changes.
    fn covered(&self, known: &Items) -> bool {
        let paths = |path| self.parts.iter().any(|part| part.gate_paths.contains(path));
        let tests = |test| self.parts.iter().any(|part| part.lost_tests.contains(test));
        self.head.covered(known)
            || self.head.gate_paths.iter().all(paths)
                && self.head.lost_tests.iter().all(tests)
                && self.each_part(|part| part.covered(known))
    }
}

/// What the queue and the receipts say about one head at the time it is judged.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Place {
    pub in_queue: bool,
    /// A receipt says that an enqueue of this head may have reached GitHub.
    pub sent_before: bool,
    /// Code pull requests in the queue or sent in this tick, without this one.
    pub queued_code: usize,
}

/// What one review names: a sentence per `NO-CHECK-WEAKENED:` line, each with its planned
/// additions.
pub(crate) fn sentences(answer: &str) -> Vec<Sentence> {
    let mut planned = Vec::new();
    let mut lines = Vec::new();
    for field in unquoted_lines(answer).filter_map(coverage) {
        match field {
            Coverage::Unweakened(paths) => {
                lines.push(paths.into_iter().map(str::to_owned).collect())
            }
            Coverage::Planned(item, paths) => {
                planned.push((
                    item.to_owned(),
                    paths.into_iter().map(str::to_owned).collect(),
                ));
            }
        }
    }
    if lines.is_empty() && !planned.is_empty() {
        lines.push(BTreeSet::new());
    }
    lines
        .into_iter()
        .map(|names| Sentence {
            names,
            planned: planned.clone(),
        })
        .collect()
}

/// Guard coverage follows the same boundaries as landing vote metadata.
#[test]
fn guard_coverage_uses_every_vote_line_boundary() {
    let fields = [
        "NO-CHECK-WEAKENED: src/lib.rs",
        "PLANNED-ADDITION: demo:ONE src/new.rs",
    ];
    let expected = sentences(&fields.join("\n"));
    assert_eq!(expected[0].names, ["src/lib.rs".into()].into());
    assert_eq!(
        expected[0].planned,
        [("demo:ONE".into(), vec!["src/new.rs".into()])]
    );
    for boundary in [
        "\n", "\r", "\r\n", "\x0b", "\x0c", "\x1c", "\x1d", "\x1e", "\u{85}", "\u{2028}",
        "\u{2029}",
    ] {
        assert_eq!(sentences(&fields.join(boundary)), expected, "{boundary:?}");
    }
}

/// Reject prose even when it follows a real gate path on a coverage line.
#[test]
fn coverage_cannot_turn_unlabeled_prose_into_paths() {
    for (answer, expected) in [
        ("deploy/unit.service loses_a_test is a high finding", false),
        (
            "deploy/unit.service loses_a_test Final decision: FAIL",
            false,
        ),
        ("deploy/unit.service, loses_a_test", true),
    ] {
        let work = Work {
            gate_paths: vec!["deploy/unit.service".into()],
            lost_tests: vec![LostTest {
                path: "src/lib.rs".into(),
                name: "loses_a_test".into(),
            }],
            votes: Votes {
                sentences: sentences(&format!("NO-CHECK-WEAKENED: {answer}")),
                ..Votes::default()
            },
            ..Work::default()
        };
        assert_eq!(work.covered(&Items::new()), expected, "{answer}");
    }
}

/// The refusals that hold without reading anything but the list.
pub(crate) fn listed_refusals(listed: &Listed) -> Vec<&'static str> {
    [
        ("draft", listed.draft),
        ("parked", listed.parked),
        ("base", !listed.base_is_main),
    ]
    .into_iter()
    .filter_map(|(word, holds)| holds.then_some(word))
    .collect()
}

/// Every refusal of one head, in the order of the specification's table.
pub(crate) fn judge(
    listed: &Listed,
    facts: &Facts,
    place: Place,
    known: &Items,
) -> Vec<&'static str> {
    let mut refusals = listed_refusals(listed);
    let keys = &facts.head.keys;
    let named = !keys.is_empty() && keys.iter().all(|key| known.contains_key(key));
    refusals.extend(
        [
            ("no-item", !named),
            ("no-vote", !facts.counting()),
            ("high", facts.high()),
            ("ci", !facts.ci_green),
            ("gate-sentence", !facts.covered(known)),
            ("main-red", facts.main_refused),
            (
                "queue-full",
                !place.in_queue && !facts.spec_only && place.queued_code >= QUEUE_CAP,
            ),
            ("queued-before", place.sent_before && !place.in_queue),
        ]
        .into_iter()
        .filter_map(|(word, holds)| holds.then_some(word)),
    );
    refusals
}
