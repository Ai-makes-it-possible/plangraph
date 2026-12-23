//! Join one list of split review seats: every attempt, ended or not, and slots being admitted.
use pg_worker_core::review_split::{
    evaluate_review_join, reusable_part_receipts, validate_review_join, ReviewHunk, ReviewManifest,
    ReviewPart, SeatVerdict,
};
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
fn a_queued_seat_keeps_full_coverage_pending() {
    let mut seats = covered();
    seats.push(json!({"status":"queued"}));
    assert_eq!(verdict(seats), SeatVerdict::Pending);
}

#[test]
fn a_family_that_dissented_on_a_part_carries_no_pass_for_it_into_a_later_round() {
    let mut old = manifest();
    old.criteria_digest = "criteria".into();
    for part in &mut old.parts {
        part.dependency_digest = "callers".into();
        part.hunks = vec![ReviewHunk {
            paths: part.paths.clone(),
            patch_start: 0,
            patch_end: 1,
            changed_lines: 1,
        }];
    }
    let mut next = old.clone();
    next.head = "c".repeat(40);
    let answered = |run, index, answer| {
        let mut seat = seat(run, index, answer);
        seat["review_group"]["manifest_digest"] = json!(old.digest());
        seat
    };
    let history = json!({"manifest":old,"seats":[
        answered(1, 0, "VERDICT: PASS"),
        answered(2, 0, "VERDICT: REQUEST_CHANGES"),
        answered(3, 1, "VERDICT: PASS"),
    ]});
    let reused = reusable_part_receipts(&next, &history);
    let runs: Vec<_> = reused.iter().map(|proof| proof["run_id"].clone()).collect();
    assert_eq!(runs, [json!(format!("run-{:032x}", 3))]);
}

#[test]
fn the_integration_witness_is_a_valid_passing_vote() {
    let manifest = manifest();
    let mut failed = seat(1, 1, "VERDICT: PASS");
    failed["status"] = "failed".into();
    failed["exit_code"] = 1.into();
    let mut other = seat(2, 1, "VERDICT: REQUEST_CHANGES");
    other["served_family"] = "deepseek".into();
    other["chosen_leg"] = json!({"id":"opencode-go-deepseek-v4-flash","family":"deepseek"});
    let seats = [
        failed,
        other,
        seat(3, 1, "VERDICT: PASS"),
        seat(4, 0, "VERDICT: PASS"),
    ];
    let join =
        evaluate_review_join(&manifest, &manifest.head, &[], &seats, &[], &Value::Null, 1).unwrap();
    assert_eq!(join.witness, Some(format!("run-{:032x}", 3)));
}

/// A later dispatch can cut the same head differently. Its pass counts only for the same scope,
/// and its dissent always counts.
#[test]
fn a_seat_of_another_dispatch_of_the_same_head_counts() {
    let other = |index, answer, patch: &str| {
        let mut seat = seat(9, index, answer);
        seat["review_group"]["manifest_digest"] = json!("other");
        seat["review_group"]["patch_digest"] = json!(patch);
        seat
    };
    for (answer, patch, expected) in [
        ("VERDICT: PASS", "patch-0", SeatVerdict::Pass),
        ("VERDICT: PASS", "patch-other", SeatVerdict::Pending),
        (
            "VERDICT: REQUEST_CHANGES",
            "patch-0",
            SeatVerdict::RequestChanges,
        ),
        (
            "VERDICT: REQUEST_CHANGES",
            "patch-other",
            SeatVerdict::RequestChanges,
        ),
    ] {
        let seats = vec![other(0, answer, patch), seat(2, 1, "VERDICT: PASS")];
        assert_eq!(verdict(seats), expected, "{answer} {patch}");
    }
}
