//! `plangraph landing arm-pr` computes a pull request's GO binding from stored evidence.
#![cfg(target_os = "linux")]

#[path = "go_binding/support.rs"]
mod support;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::Value;
use std::fs;
use support::{commit, git, Review, World, CLAUDE};

/// Trailers of a commit that names its item and its writer.
fn keyed() -> String {
    format!("Plan-Item: demo:A\n{CLAUDE}")
}

/// The names of the inputs a report calls missing.
fn inputs(report: &Value) -> Vec<&str> {
    report["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["input"].as_str().unwrap())
        .collect()
}

/// Assert that the head is not armable for `input` and that nothing was sent.
#[track_caller]
fn refused(world: &World, head: &str, extra: &[&str], input: &str) {
    let mut args = vec!["--apply"];
    args.extend_from_slice(extra);
    let (code, report) = world.arm(head, &args);
    assert_eq!(code, 1, "{report}");
    assert_eq!(report["pass"], false, "{report}");
    assert!(inputs(&report).contains(&input), "{input}: {report}");
    assert!(world.mutations().is_empty(), "{report}");
}

/// Only a complete set of evidence for the exact head arms, once.
#[test]
fn arm_pr_requires_exact_stored_evidence() {
    let world = World::new(&keyed());
    refused(&world, &world.head, &[], "go_review_verdicts_missing");
    for wrong in [
        Review {
            head: world.base.clone(),
            ..world.passing()
        },
        Review {
            key: "demo:B",
            ..world.passing()
        },
        Review {
            family: "claude",
            ..world.passing()
        },
    ] {
        world.forget_reviews();
        world.review("run-wrong", wrong);
        refused(&world, &world.head, &[], "go_review_verdicts_missing");
    }
    world.forget_reviews();
    world.review("run-first", world.passing());
    world.review("run-replay", world.passing());

    let (code, preview) = world.arm(&world.head, &[]);
    assert_eq!(code, 0, "{preview}");
    assert_eq!(preview["keys"], serde_json::json!(["demo:A"]));
    assert_eq!(preview["armed"], false);
    assert!(world.mutations().is_empty());

    refused(&world, &world.base, &[], "go_pull_request_unverified");

    let (code, applied) = world.arm(&world.head, &["--apply"]);
    assert_eq!(code, 0, "{applied}");
    assert_eq!(applied["armed"], true);
    let mutations = world.mutations();
    assert_eq!(mutations.len(), 1);
    assert!(mutations[0].contains("expectedHeadOid"));
    assert!(mutations[0].contains(&format!("head={}", world.head)));

    let (code, again) = world.arm(&world.head, &["--apply"]);
    assert_eq!(code, 0, "{again}");
    assert_eq!(world.mutations().len(), 1, "a queued head is armed once");
}

/// A lost answer never causes a second queue request.
#[test]
fn a_lost_queue_response_is_read_back_instead_of_sent_again() {
    let world = World::new(&keyed());
    world.review("run-pass", world.passing());
    fs::write(world.path("lose"), "").unwrap();
    let (code, report) = world.arm(&world.head, &["--apply"]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["armed"], true);
    assert_eq!(world.mutations().len(), 1);
}

/// Each absent input is reported by its own name.
#[test]
fn go_binding_names_missing_inputs_per_pr() {
    let world = World::new(&keyed());
    world.review("run-pass", world.passing());
    for (app, conclusion) in [(15, "failure"), (99, "success")] {
        world.checks(app, conclusion);
        refused(&world, &world.head, &[], "go_required_checks_unverified");
    }
    world.checks(15, "success");
    world.review(
        "run-block",
        Review {
            verdict: "REQUEST_CHANGES",
            ..world.passing()
        },
    );
    refused(&world, &world.head, &[], "go_review_verdicts_missing");

    let world = World::new("Plan-Item: demo:A");
    world.review("run-pass", world.passing());
    refused(&world, &world.head, &[], "go_writer_provenance_missing");

    let world = World::new(CLAUDE);
    world.review("run-pass", world.passing());
    refused(&world, &world.head, &[], "go_item_keys_unverified");

    let world = World::new(&keyed());
    world.review("run-pass", world.passing());
    let record = world.path("state/runs/run-pass/checked-review-1.json");
    let altered = fs::read_to_string(&record).unwrap() + " ";
    fs::write(record, altered).unwrap();
    refused(&world, &world.head, &[], "go_review_verdicts_missing");
}

/// A review of a fix needs a review of what it starts from.
#[test]
fn a_fix_review_counts_only_on_top_of_a_reviewed_head() {
    let world = World::new(&keyed());
    let repo = world.repo();
    fs::write(repo.join("fix.txt"), "fix\n").unwrap();
    commit(&repo, &format!("fix\n\n{}", keyed()));
    let fixed = git(&repo, &["rev-parse", "HEAD"]);
    world.publish(&fixed);
    let checks = fs::read_to_string(world.path("checks.json")).unwrap();
    fs::write(
        world.path("checks.json"),
        checks.replace(&world.head, &fixed),
    )
    .unwrap();
    let delta = || Review {
        base: world.head.clone(),
        head: fixed.clone(),
        ..world.passing()
    };
    world.review("run-delta", delta());
    refused(&world, &fixed, &[], "go_review_coverage_unverified");

    world.review(
        "run-first",
        Review {
            verdict: "REQUEST_CHANGES",
            ..world.passing()
        },
    );
    let (code, report) = world.arm(&fixed, &[]);
    assert_eq!(code, 0, "{report}");
}

/// Review files follow the same rules as stored reviews.
#[test]
fn a_review_folder_gives_credit_only_for_a_clean_outside_verdict_on_the_head() {
    let world = World::new(&keyed());
    let folder = world.path("reviews");
    let folder_arg = folder.to_str().unwrap().to_owned();
    let extra = ["--reviews", folder_arg.as_str()];
    let answer = |reviewer: &str, head: &str, last: &str| {
        fs::write(
            folder.join("vote.answer.md"),
            format!("REVIEWER: {reviewer}\n{head}\nfindings\n{last}\n"),
        )
        .unwrap();
    };
    let head = format!("HEAD: {}", world.head);
    let clean = "PASS HIGH=0 MED=0 LOW=2";
    fs::write(
        folder.join("vote.question.md"),
        format!("{head}\nreview it\n"),
    )
    .unwrap();
    for (reviewer, head, last) in [
        ("gpt-6.2-sol", "", clean),
        ("gpt-6.2-sol", head.as_str(), "PASS HIGH=1 MED=0 LOW=0"),
        ("gpt-6.2-sol", head.as_str(), "PASS HIGH=0 MED=1 LOW=0"),
        ("gpt-6.2-sol", head.as_str(), "PASS"),
        ("claude-sonnet-5-5", head.as_str(), clean),
    ] {
        answer(reviewer, head, last);
        refused(&world, &world.head, &extra, "go_review_verdicts_missing");
    }
    answer("gpt-6.2-sol", &head, clean);
    let (code, report) = world.arm(&world.head, &extra);
    assert_eq!(code, 0, "{report}");
    refused(&world, &world.head, &[], "go_review_verdicts_missing");
}

/// A gate path arms only with a decision row that names the pull request.
#[test]
fn a_gate_path_needs_the_number_of_a_decision_row_that_grants_it() {
    let world = World::touching(".github/workflows/new.yml", &keyed());
    world.review("run-pass", world.passing());
    refused(&world, &world.head, &[], "go_gate_path_grant_missing");
    let (_, report) = world.arm(&world.head, &[]);
    assert_eq!(
        report["gate_paths"],
        serde_json::json!([".github/workflows/new.yml"])
    );
    let book = world.path("DECISIONS.md");
    fs::write(
        &book,
        "| D-10 | demo | grant for #8 |\n| D-11 | demo | GO #7 |\n",
    )
    .unwrap();
    let book = book.to_str().unwrap().to_owned();
    for number in ["D-10", "D-12"] {
        let extra = ["--grant", number, "--decisions", book.as_str()];
        refused(&world, &world.head, &extra, "go_gate_path_grant_missing");
    }
    let (code, report) = world.arm(&world.head, &["--grant", "D-11", "--decisions", &book]);
    assert_eq!(code, 0, "{report}");
}

/// A hand-written GO row is no input of arming.
#[test]
fn legacy_go_can_annotate_close_but_cannot_arm() {
    let world = World::new(&keyed());
    let book = world.path("DECISIONS.md");
    fs::write(
        &book,
        format!("| D-11 | demo | GO #7; GO-HEAD {} demo:A |\n", world.head),
    )
    .unwrap();
    let book = book.to_str().unwrap().to_owned();
    let extra = ["--grant", "D-11", "--decisions", book.as_str()];
    refused(&world, &world.head, &extra, "go_review_verdicts_missing");
}

/// An earlier red blocks arming until it has passed on the head.
#[test]
fn arm_pr_waits_for_every_earlier_red() {
    let world = World::new(&format!("{CLAUDE}\nPlan-Item: demo:A"));
    world.review("run-first", world.passing());
    world.tests_workflow();
    world.history(&[(11, "startup_failure", 0), (9, "success", 0)]);
    let input = "go_earlier_reds_unsettled";
    refused(&world, &world.head, &[], input);

    let replay = [
        "land-train",
        "replay-prior-ci",
        "--repo",
        ".",
        "--branch",
        "topic",
    ];
    let output = world.plangraph(&[&replay[..], &["--head", &world.head]].concat());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (code, report) = world.arm(&world.head, &[]);
    assert_eq!(
        (code, &report["pass"]),
        (0, &serde_json::json!(true)),
        "{report}"
    );

    world.history(&[
        (12, "failure", 1),
        (11, "startup_failure", 0),
        (9, "success", 0),
    ]);
    refused(&world, &world.head, &["--apply"], input);
}
