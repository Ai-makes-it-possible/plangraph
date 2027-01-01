//! The batch vote counts only when the review it names, read back from its folder, agrees.
use super::batch_votes::{read_roots, Index};
use super::collect::veto;
use super::judge::{Facts, Work};
use pg_worker_core::review_split::digest;
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs, path::Path};

const SLUG: &str = "fleet/plangraph";
const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";
const WRITER: &str = "run-00000000000000000000000000000001";
const REVIEW: &str = "run-00000000000000000000000000000002";

fn seat(text: &str) -> Value {
    json!({"run_id":REVIEW,"head":HEAD,"verdict":"ACCEPT","text":text})
}

fn clean() -> Value {
    seat("Looks right.\nTEST-GAMING: no\nHEAD: 2222222222222222222222222222222222222222\nVERDICT: ACCEPT")
}

struct Case {
    basis: Value,
    review: Value,
    writers: Vec<&'static str>,
    high: u64,
    tamper: bool,
}

impl Case {
    fn new() -> Self {
        let review = json!({"run_id":REVIEW,"head":HEAD,"seats":[clean()]});
        Self {
            basis: json!({"head":HEAD,"base":BASE,"diff_base":BASE,"observed_main":BASE}),
            review,
            writers: vec!["gpt"],
            high: 0,
            tamper: false,
        }
    }

    /// Store the vote and the review it names below `root`.
    fn store(&self, root: &Path) {
        let bytes = serde_json::to_vec(&self.review).unwrap();
        let sha = digest(&bytes);
        let dir = root.join(WRITER);
        fs::create_dir_all(dir.join("chain")).unwrap();
        fs::create_dir_all(dir.join("reviews")).unwrap();
        let stored = if self.tamper {
            // The same accepting review with other bytes than the digest names.
            serde_json::to_vec_pretty(&self.review).unwrap()
        } else {
            bytes.clone()
        };
        fs::write(dir.join(format!("reviews/vote-{sha}.json")), stored).unwrap();
        let vote = json!({
            "schema":1,"batch_id":"fixture","writer_run_id":WRITER,"repository":SLUG,
            "items":[],"time":"2026-12-31T10:00:00Z","attempt":1,"state":"accepted",
            "reason":"review accepted","head":HEAD,"basis":self.basis,"seats":[],"waiting":[],
            "summary":{"items_sha256":"2".repeat(64),"writer_families":["gpt"],
                "reader_families":{"claude":{"seats":1,"accepted":1,"high":self.high,"med":0,"low":0}},
                "review_sha256":sha,"review_run_id":REVIEW}
        });
        fs::write(dir.join("chain/vote.json"), vote.to_string()).unwrap();
    }

    fn approved(&self) -> bool {
        let root = tempfile::tempdir().unwrap();
        self.store(root.path());
        let index = read_roots(vec![(root.path().to_owned(), false)]).unwrap();
        let writers: BTreeSet<String> = self.writers.iter().map(|w| (*w).to_owned()).collect();
        index.approved(SLUG, HEAD, BASE, &writers)
    }
}

#[test]
fn an_independent_accepted_review_of_the_whole_range_counts() {
    assert!(Case::new().approved());
}

#[test]
fn a_review_of_only_the_changes_since_an_earlier_round_never_counts_for_the_whole_head() {
    let mut case = Case::new();
    case.basis["diff_base"] = json!("3".repeat(40));
    assert!(!case.approved());
}

#[test]
fn a_range_other_than_the_pull_request_does_not_count() {
    let mut case = Case::new();
    case.basis["base"] = json!("3".repeat(40));
    case.basis["diff_base"] = json!("3".repeat(40));
    assert!(!case.approved());
}

#[test]
fn test_gaming_or_a_missing_statement_does_not_count() {
    for text in ["TEST-GAMING: yes\nVERDICT: ACCEPT", "VERDICT: ACCEPT"] {
        let mut case = Case::new();
        case.review = json!({"run_id":REVIEW,"head":HEAD,"seats":[seat(text)]});
        assert!(!case.approved(), "{text}");
    }
}

#[test]
fn a_high_in_the_review_or_the_summary_does_not_count() {
    let mut case = Case::new();
    case.review = json!({"run_id":REVIEW,"head":HEAD,"seats":[seat(
        "HIGH a.rs:1 breaks it\nTEST-GAMING: no\nVERDICT: ACCEPT")]});
    assert!(!case.approved());
    let mut case = Case::new();
    case.high = 1;
    assert!(!case.approved());
}

#[test]
fn only_a_family_outside_the_writers_votes() {
    let mut case = Case::new();
    case.writers = vec!["claude"];
    assert!(!case.approved());
}

#[test]
fn a_stored_review_that_differs_from_its_digest_does_not_count() {
    let mut case = Case::new();
    case.tamper = true;
    assert!(!case.approved());
}

#[test]
fn a_review_stored_for_another_head_does_not_count() {
    let mut case = Case::new();
    case.review = json!({"run_id":REVIEW,"head":"3".repeat(40),"seats":[clean()]});
    assert!(!case.approved());
}

#[test]
fn a_basis_of_another_head_does_not_count() {
    let mut case = Case::new();
    case.basis["head"] = json!("3".repeat(40));
    assert!(!case.approved());
}

#[test]
fn an_unreadable_root_is_an_error_and_not_a_missing_vote() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("gone");
    assert!(read_roots(vec![(missing, true)]).is_err());
}

fn mirrored_high(head: &str) -> Index {
    let mirror = tempfile::tempdir().unwrap();
    let run = mirror.path().join("run-00000000000000000000000000000003");
    fs::create_dir_all(&run).unwrap();
    let record = super::tests::fixture::seat(
        head,
        "claude",
        "HIGH a.rs:1 breaks it\nTEST-GAMING: no\nVERDICT: REQUEST_CHANGES",
    );
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    read_roots(vec![(mirror.path().to_owned(), true)]).unwrap()
}

#[test]
fn a_high_in_a_mirrored_review_vetoes_the_head() {
    let index = mirrored_high(HEAD);
    assert!(index.vetoed(HEAD));
    assert!(!index.vetoed(BASE));
}

#[test]
fn a_mirrored_high_on_a_part_of_a_join_vetoes_the_join() {
    let index = mirrored_high(HEAD);
    let mut facts = Facts {
        parts: vec![Work::default(), Work::default()],
        ..Facts::default()
    };
    facts.parts[0].votes.counting = true;
    facts.parts[1].votes.counting = true;
    assert!(veto(&index, BASE, &[BASE, HEAD], &mut facts));
    assert!(facts.high());
    assert!(!facts.parts[1].votes.counting);
    assert!(facts.parts[0].votes.counting);
    assert!(!veto(&index, BASE, &[BASE, BASE], &mut Facts::default()));
}
