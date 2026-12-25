//! Reuse across first-parent history, replayed through the workflow's policy step.
use super::{commit, fs, git, json, write, write_ready_script, Stack, PROGRAM, UNLISTED};
use pg_worker_core::ci_base_policy::{DIGEST, MAIN_ARTIFACT, PUBLISHER};

/// Records the limit each call is given and applies it with the system's `timeout`.
const TIMEOUT: &str = r#"#!/bin/sh
[ -n "${FIXTURE:-}" ] || exit 0
echo "$*" >> "$FIXTURE/limits"
exec /usr/bin/timeout "$@"
"#;

/// Make every GitHub lookup consume a measurable share of the common deadline.
pub(super) fn record_deadline(stack: &Stack) {
    write_ready_script(&stack.fixture.path("bin"), "timeout", TIMEOUT);
    write(&stack.fixture.path("delay"), "0.3");
}

/// Check that each expected command spends what is left of the budget started before discovery.
pub(super) fn assert_shared_deadline(stack: &Stack, commands: &[&str]) {
    let calls = fs::read_to_string(stack.fixture.path("limits")).unwrap();
    let limits: Vec<_> = calls
        .lines()
        .map(|call| {
            let args = call.strip_prefix("-s KILL ").expect(call);
            let (seconds, command) = args.split_once(' ').unwrap();
            (seconds.parse::<f64>().unwrap(), command)
        })
        .collect();
    assert!(limits[0].1.contains("event=push"), "{calls}");
    assert!(limits[0].0 <= 60.0, "{calls}");
    for command in commands {
        assert!(
            limits.iter().any(|(_, call)| call.contains(command)),
            "{command}: {calls}"
        );
    }
    for pair in limits.windows(2) {
        let delay = if pair[0].1.starts_with("gh ") {
            0.3
        } else {
            0.0
        };
        assert!(pair[1].0 <= pair[0].0 - delay, "{calls}");
    }
}

/// Extend the stack with ordinary commits, returning the last first-parent SHA.
fn extend(stack: &Stack, count: usize) -> String {
    let repo = stack.fixture.path("repo");
    git(&repo, &["checkout", "-q", &stack.queue_base]);
    for index in 0..count {
        commit(&repo, &[("docs/iteration.md", &index.to_string())]);
    }
    git(&repo, &["rev-parse", "HEAD"])
}

/// Both event types can take a publication two steps back, across an ordinary commit and a merge.
#[test]
fn a_main_publication_two_first_parents_back_is_reused() {
    let mut stack = Stack::new(&[UNLISTED]);
    stack.serve(&stack.records());
    let program = stack.fixture.publish();
    let base = extend(&stack, 1);
    for event in ["pull_request", "merge_group"] {
        stack.fixture.event = event;
        let outcome = stack.fixture.step("select", &base, "");
        if event == "pull_request" {
            assert!(!outcome.calls.contains("event=merge_group"));
            outcome.assert_fetched(&program);
            assert!(
                outcome.log.contains(&format!(
                    "published by push run 5 at commit {}, 2 steps back",
                    stack.entry_base
                )),
                "{}",
                outcome.log
            );
            assert_eq!(outcome.calls.matches("branch=main&per_page=100").count(), 1);
        } else {
            outcome.assert_fetched(PROGRAM.as_bytes());
        }
    }
}

/// Without the entry's report, the next usable ancestor is the older main publication.
#[test]
fn a_merge_run_without_a_readable_report_uses_the_older_main_publication() {
    let stack = Stack::new(&[UNLISTED]);
    let mut records = stack.records();
    records.said["job"]["steps"][2]["conclusion"] = json!(null);
    stack.serve(&records);
    let program = stack.fixture.publish();
    let base = extend(&stack, 1);
    record_deadline(&stack);
    let outcome = stack.fixture.step("select", &base, "");
    outcome.assert_fetched(&program);
    assert!(outcome.calls.contains("runs/7/jobs"), "{}", outcome.calls);
    assert!(!outcome.calls.contains("artifacts/31"), "{}", outcome.calls);
    assert_shared_deadline(
        &stack,
        &[
            "diff",
            "branch=main&per_page=100",
            "event=merge_group&per_page=100",
            "runs/7/jobs",
            "runs/5/jobs",
            "run download",
            "sha256sum",
            "tar",
        ],
    );
}

/// Even at an ancestor, a hand-over needs a successful or still-running select job and a valid report.
#[test]
fn an_ancestor_hand_over_needs_the_same_provenance_and_digest() {
    let stack = Stack::new(&[UNLISTED]);
    let base = extend(&stack, 1);
    let records = stack.records();
    for (case, field, value, reached) in [
        (
            "pull request",
            "/run/event",
            json!("pull_request"),
            "event=merge_group&per_page=100",
        ),
        (
            "foreign repository",
            "/run/repository/id",
            json!(78),
            "event=merge_group&per_page=100",
        ),
        (
            "failed job",
            "/job/conclusion",
            json!("failure"),
            "runs/7/jobs",
        ),
        (
            "wrong digest",
            "/job/steps/2/name",
            json!(super::reported("31", &"0".repeat(64))),
            "artifacts/31/zip",
        ),
    ] {
        let mut changed = records.clone();
        *changed.said.pointer_mut(field).unwrap() = value;
        stack.serve(&changed);
        let outcome = stack.fixture.step("select", &base, "");
        outcome.assert_compiled(case);
        assert!(outcome.calls.contains(reached), "{case}: {}", outcome.calls);
        if case != "wrong digest" {
            assert!(
                !outcome.calls.contains("artifacts/31"),
                "{case}: {}",
                outcome.calls
            );
        } else {
            assert!(
                outcome.log.contains("differs from the expected one"),
                "{}",
                outcome.log
            );
        }
    }
}

/// A step that changes any build input blocks even an otherwise usable publication below it.
#[test]
fn the_history_walk_stops_at_each_kind_of_build_input() {
    for path in [
        "rust/plangraph-cli/src/ci_select/selection.rs",
        "rust/Cargo.lock",
        "rust-toolchain.toml",
        "rust/.cargo/config.toml",
    ] {
        let stack = Stack::new(&[(path, "changed\n")]);
        stack.serve(&stack.records());
        stack.fixture.publish();
        let base = extend(&stack, 1);
        let outcome = stack.fixture.step("select", &base, "");
        outcome.assert_compiled(path);
        assert!(
            outcome.log.contains(&format!("changes {path}")),
            "{}",
            outcome.log
        );
        assert!(!outcome.calls.contains("runs/5/jobs"), "{}", outcome.calls);
    }
}

/// The tenth ancestor is eligible, the eleventh is outside the search, and the list is reused.
#[test]
fn the_history_walk_checks_the_tenth_ancestor_and_stops() {
    let mut stack = Stack::new(&[UNLISTED]);
    stack.serve(&stack.records());
    let program = stack.fixture.publish();
    stack.fixture.event = "pull_request";
    let tenth = extend(&stack, 9);
    let outcome = stack.fixture.step("select", &tenth, "");
    outcome.assert_fetched(&program);
    assert!(outcome.log.contains("10 steps back"), "{}", outcome.log);
    assert_eq!(outcome.calls.matches("branch=main&per_page=100").count(), 1);

    let eleventh = extend(&stack, 10);
    let outcome = stack.fixture.step("select", &eleventh, "");
    outcome.assert_compiled("eleventh ancestor");
    assert!(!outcome.calls.contains("runs/5/jobs"), "{}", outcome.calls);
}

/// A published ancestor is subject to the same publisher and tar digest checks as an exact hit.
#[test]
fn a_published_ancestor_with_a_failed_job_or_wrong_digest_is_refused() {
    let mut stack = Stack::new(&[UNLISTED]);
    stack.serve(&stack.records());
    stack.fixture.publish();
    stack.fixture.event = "pull_request";
    let base = extend(&stack, 1);
    let run = stack.fixture.run_record();
    stack.fixture.api(&run, PUBLISHER, json!("failure"));
    let outcome = stack.fixture.step("select", &base, "");
    outcome.assert_compiled("failed publisher");
    assert!(outcome.calls.contains("runs/5/jobs"), "{}", outcome.calls);
    assert!(!outcome.calls.contains("run download"), "{}", outcome.calls);

    stack.fixture.api(&run, PUBLISHER, json!("success"));
    write(
        &stack.fixture.artifact(5, MAIN_ARTIFACT).join(DIGEST),
        "0".repeat(64),
    );
    let outcome = stack.fixture.step("select", &base, "");
    outcome.assert_compiled("wrong tar digest");
    assert!(outcome.calls.contains("run download"), "{}", outcome.calls);
    assert!(
        outcome.log.contains("differs from the expected one"),
        "{}",
        outcome.log
    );
}
