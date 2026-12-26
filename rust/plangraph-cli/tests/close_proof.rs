use plangraph_cli::close_proof::{
    points, Acceptance, Check, Item, PointKind, Proofs, Refusal, TestProof,
};
use std::collections::BTreeSet;

#[path = "close_proof/watch.rs"]
mod watch;

#[test]
fn a_done_text_is_split_into_its_points() {
    let actual = points(
        "Merged, CI green, reviewed outside every writer family. \
         By test: The default is 1.5 seconds; The report is written to state.json. \
         Live: The new command prints ready; A repeat leaves the service ready.",
    );
    let actual: Vec<_> = actual
        .iter()
        .map(|point| (point.kind, point.words))
        .collect();
    assert_eq!(
        actual,
        [
            (PointKind::Merge, "Merged"),
            (PointKind::Ci, "CI green"),
            (PointKind::Review, "reviewed outside every writer family"),
            (PointKind::Test, "The default is 1.5 seconds"),
            (PointKind::Test, "The report is written to state.json"),
            (PointKind::Live, "The new command prints ready"),
            (PointKind::Live, "A repeat leaves the service ready"),
        ]
    );
}

#[test]
fn three_points_two_proofs_stays_open_and_names_the_third() {
    let item = Item {
        key: "fixture:THREE",
        kind: "lane",
        done: "By test: First; Second; Third.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse(
        "THREE",
        br#"
key = "fixture:THREE"
[[checks]]
point = "First"
test = { file = "rust/example/tests/sample.rs", name = "first" }
[[checks]]
point = "Second"
test = { file = "rust/example/tests/sample.rs", name = "second" }
"#,
    )
    .unwrap();
    let tests = plan
        .validate(&item, |_| true, |_| None)
        .unwrap()
        .into_iter()
        .zip(["First", "Second"])
        .map(|(check, point)| {
            let Check::Test(test) = check else {
                panic!("expected a test");
            };
            TestProof {
                test: test.clone(),
                run: 1,
                point: point.into(),
                acceptance_digest: plan.digest().into(),
            }
        })
        .collect();
    let proofs = Proofs {
        merged: true,
        ci_run: Some(1),
        reviewed: true,
        tests,
        ..Proofs::default()
    };
    assert_eq!(
        proofs.decide(&item, Some(&plan)),
        Err(Refusal(vec!["Third".into()])),
    );
}

#[test]
fn a_missing_test_is_refused() {
    let item = Item {
        key: "fixture:MISSING",
        kind: "lane",
        done: "By test: Named.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse(
        "MISSING",
        br#"
key = "fixture:MISSING"
[[checks]]
point = "Named"
test = { file = "rust/example/tests/sample.rs", name = "missing" }
"#,
    )
    .unwrap();
    assert!(plan
        .validate(&item, |_| false, |_| None)
        .unwrap_err()
        .contains("missing"));
}

#[test]
fn a_program_outside_the_receipt_is_refused() {
    let item = Item {
        key: "fixture:OUTSIDE",
        kind: "lane",
        done: "Live: Healthy.",
        evidence_kinds: &[],
    };
    let plan = Acceptance::parse(
        "OUTSIDE",
        br#"
key = "fixture:OUTSIDE"
[[checks]]
point = "Healthy"
live = { command = ["foreign", "health"], expected = "ok\n", timeout_secs = 2, computers = ["node-a"] }
"#,
    )
    .unwrap();
    assert!(plan
        .validate(&item, |_| false, |_| Some(BTreeSet::from(["other".into()])))
        .unwrap_err()
        .contains("outside the release receipt"));
}

#[test]
fn a_decision_row_alone_closes_no_code_item() {
    let item = Item {
        key: "fixture:CODE",
        kind: "lane",
        done: "Merged, CI green, reviewed outside every writer family. By test: Works.",
        evidence_kinds: &["decision".into()],
    };
    assert!(Proofs {
        verified_decision: true,
        ..Proofs::default()
    }
    .decide(&item, None)
    .is_err());
}

#[test]
fn an_owner_question_still_closes_on_its_decision() {
    let item = Item {
        key: "fixture:QUESTION",
        kind: "decision",
        done: "The owner records a choice.",
        evidence_kinds: &["decision".into()],
    };
    assert!(Proofs {
        verified_decision: true,
        ..Proofs::default()
    }
    .decide(&item, None)
    .is_ok());
}
