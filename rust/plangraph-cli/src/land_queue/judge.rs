//! The landing rule (D-7658) over the facts of one head. No I/O: every refusal of one pull
//! request is listed, and a head without any may be queued.
use std::collections::BTreeSet;

/// The most code pull requests the merge queue may hold (D-7449).
pub(crate) const QUEUE_CAP: usize = 3;
/// The line of a review that names every changed gate path and lost test.
pub(crate) const SENTENCE: &str = "NO-CHECK-WEAKENED:";

/// What the reviews of exactly one head say, outside the writer families only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Votes {
    /// A whole review without a HIGH finding counts.
    pub counting: bool,
    /// Some review of the head has a HIGH finding.
    pub high: bool,
    /// The names each `NO-CHECK-WEAKENED:` line of a counting review lists.
    pub sentences: Vec<BTreeSet<String>>,
}

/// A Rust test the head no longer has, by its file at the merge base and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LostTest {
    pub path: String,
    pub name: String,
}

impl LostTest {
    /// Whether a sentence names this test, alone or with its file.
    fn named(&self, names: &BTreeSet<String>) -> bool {
        names.contains(&self.name) || names.contains(&format!("{}::{}", self.path, self.name))
    }
}

/// The facts the list answer alone states, so they hold also when the rest cannot be read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Listed {
    pub draft: bool,
    pub parked: bool,
    pub base_is_main: bool,
}

/// What Git, the reviews and the checks say about one head.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    pub keys: Vec<String>,
    pub votes: Votes,
    pub ci_green: bool,
    pub gate_paths: Vec<String>,
    pub lost_tests: Vec<LostTest>,
    pub main_refused: bool,
    pub spec_only: bool,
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

/// The names a `NO-CHECK-WEAKENED:` line lists.
pub(crate) fn sentence_names(answer: &str) -> Vec<BTreeSet<String>> {
    pg_worker_core::review_split::unquoted_lines(answer)
        .filter_map(|line| {
            let line = line
                .trim()
                .trim_start_matches(['-', '*', ' '])
                .strip_prefix(SENTENCE)?;
            Some(
                line.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                    .map(|word| word.trim_matches(['`', '*']).trim_end_matches('.'))
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )
        })
        .collect()
}

/// Whether a head that changes gates or loses tests has a review that names all of them.
fn sentence_covers(facts: &Facts) -> bool {
    (facts.gate_paths.is_empty() && facts.lost_tests.is_empty())
        || facts.votes.sentences.iter().any(|names| {
            facts.gate_paths.iter().all(|path| names.contains(path))
                && facts.lost_tests.iter().all(|test| test.named(names))
        })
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
    known: &BTreeSet<String>,
) -> Vec<&'static str> {
    let mut refusals = listed_refusals(listed);
    let named = !facts.keys.is_empty() && facts.keys.iter().all(|key| known.contains(key));
    refusals.extend(
        [
            ("no-item", !named),
            ("no-vote", !facts.votes.counting),
            ("high", facts.votes.high),
            ("ci", !facts.ci_green),
            ("gate-sentence", !sentence_covers(facts)),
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
