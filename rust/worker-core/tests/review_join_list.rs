//! Join one list of split review seats: every attempt, ended or not, and slots being admitted.
use pg_worker_core::review_split::{validate_review_join, ReviewManifest, ReviewPart, SeatVerdict};
use serde_json::{json, Value};

fn manifest() -> ReviewManifest {
    ReviewManifest {
        criteria_digest: String::new(),
        base: "a".repeat(40),
        head: "b".repeat(40),
        parts: [None, Some("integration".to_owned())]
            .into_iter()
            .enumerate()
            .map(|(index, name)| ReviewPart {
                name,
                dependency_digest: String::new(),
                paths: vec![format!("src/{index}.rs")],
                hunks: vec![],
                changed_lines: 1,
                file_count: 1,
                digest: format!("patch-{index}"),
            })
            .collect(),
    }
}

/// One ended Muse attempt on one part, with the answer lines it gave.
fn seat(run: usize, index: usize, answer: &str) -> Value {
    let manifest = manifest();
    json!({"run_id":format!("run-{run:032x}"),"role":"review","status":"completed","exit_code":0,
        "head_sha":manifest.head,"served_family":"muse","served_model":"fixture",
        "witness_kind":"response-side-gateway-call-log",
        "chosen_leg":{"id":"opencode-go-muse-ember","family":"muse"},
        "review_group":{"index":index+1,"head":manifest.head,"manifest_digest":manifest.digest(),
            "patch_digest":manifest.parts[index].digest},
        "stdout_tail":format!("HEAD: {}\nFILES READ: src/0.rs\nTEST-GAMING: no\n{answer}\n", manifest.head)})
}

fn verdict(seats: Vec<Value>) -> SeatVerdict {
    let manifest = manifest();
    let group = json!({"manifest":manifest,"manifest_digest":manifest.digest(),"seats":seats});
    validate_review_join(&group, &manifest.head, &[]).unwrap()
}

fn covered() -> Vec<Value> {
    vec![seat(1, 0, "VERDICT: PASS"), seat(2, 1, "VERDICT: PASS")]
}

#[test]
fn a_blocking_finding_blocks_whatever_the_seat_concluded() {
    for severity in ["HIGH", "MED"] {
        let mut seats = covered();
        let answer = format!("FINDING: {severity} src/0.rs:1 - fixture\nVERDICT: PASS");
        seats[0] = seat(1, 0, &answer);
        assert_eq!(verdict(seats), SeatVerdict::RequestChanges, "{severity}");
    }
    let mut seats = covered();
    seats[0] = seat(1, 0, "HIGH: none\nMED: no issues\nVERDICT: PASS");
    assert_eq!(verdict(seats), SeatVerdict::Pass);
}

#[test]
fn every_attempt_of_one_family_and_part_is_counted() {
    let mut seats = covered();
    seats.push(seat(3, 0, "VERDICT: PASS"));
    assert_eq!(verdict(seats.clone()), SeatVerdict::Pass);
    seats.push(seat(4, 0, "VERDICT: REQUEST_CHANGES"));
    assert_eq!(verdict(seats), SeatVerdict::RequestChanges);
}

#[test]
fn a_slot_being_admitted_keeps_full_coverage_pending() {
    let mut seats = covered();
    seats.push(json!({"status":"queued","admitting":"opencode-go-subq-savant"}));
    assert_eq!(verdict(seats), SeatVerdict::Pending);
}
