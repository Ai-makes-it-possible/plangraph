use super::listing::{merge_queue, open_pulls};
use super::reviews::Reviews;
use super::*;
use std::process::Command;

#[path = "../../test_support/finding_cases.rs"]
mod finding_cases;
#[path = "pull_requests_fixture_tests.rs"]
mod fixture;
use fixture::*;

const SLUG: &str = "owner/name";
const HEAD: &str = "1111111111111111111111111111111111111111";
const BASE: &str = "2222222222222222222222222222222222222222";

#[test]
fn a_queued_pull_request_is_in_the_queue_at_its_place() {
    let mut world = World::new();
    world.github.queue = vec![json!({"position":2,"pullRequest":{"number":1}})];
    expect(&world, "in_queue", json!("2"));
    assert_eq!(world.rows()[0]["queue_position"], 2);
    // The queue comes before every other reason.
    world.set("isDraft", json!(true));
    world.checks(json!([failed(1, "ci-gate")]));
    expect(&world, "in_queue", json!("2"));
}

#[test]
fn a_draft_is_a_draft_even_with_a_conflict() {
    let mut world = World::new();
    world.set("isDraft", json!(true));
    world.set("mergeable", json!("CONFLICTING"));
    expect(&world, "draft", Value::Null);
}

#[test]
fn an_unmergeable_head_is_a_conflict_before_its_failed_checks() {
    let mut world = World::new();
    world.set("mergeable", json!("CONFLICTING"));
    world.checks(json!([failed(1, "ci-gate")]));
    expect(&world, "conflict", Value::Null);
    assert_eq!(world.rows()[0]["mergeable"], false);
}

#[test]
fn failed_checks_are_named_at_most_five() {
    let mut world = World::new();
    let checks: Vec<_> = ["a", "b", "c", "d", "e", "f"]
        .into_iter()
        .map(|name| run_report(2, name, "COMPLETED", json!("TIMED_OUT")))
        .collect();
    world.checks(json!(checks));
    expect(&world, "check_failed", json!("a, b, c, d, e"));
}

#[test]
fn the_newest_report_of_a_check_run_decides() {
    let mut world = World::new();
    world.accept(HEAD);
    // Listed in either order, the obsolete failure is not the report that counts.
    for checks in [
        json!([failed(1, "rerun"), passed(3, "rerun")]),
        json!([passed(3, "rerun"), failed(1, "rerun")]),
    ] {
        world.checks(checks);
        expect(&world, "decision_missing", Value::Null);
    }
    world.checks(json!([passed(1, "rerun"), failed(3, "rerun")]));
    expect(&world, "check_failed", json!("rerun"));
}

#[test]
fn a_failed_commit_status_is_a_failed_check() {
    let mut world = World::new();
    world.checks(
        json!([{"__typename":"StatusContext","context":"review","state":"FAILURE",
        "createdAt":"2026-12-02T00:00:00Z"}]),
    );
    expect(&world, "check_failed", json!("review"));
}

#[test]
fn a_review_asking_for_changes_is_an_open_finding_with_its_count() {
    let world = World::new();
    world.record(
        "run-review",
        json!({"role":"review","head_sha":HEAD,"status":"completed","exit_code":0,
            "rendered_review_answer":
                "HIGH: a.rs:1 lost\nMED: a.rs:2 slow\nLOW: a.rs:3 name\nVERDICT: REQUEST_CHANGES"}),
    );
    expect(&world, "finding_open", json!("2"));
    // A later acceptance of the same head closes them.
    world.accept(HEAD);
    expect(&world, "decision_missing", Value::Null);
}

#[test]
fn the_page_counts_the_lines_the_join_counts() {
    for &(line, blocks) in finding_cases::CASES {
        let world = World::new();
        let answer = format!("{line}\nVERDICT: PASS");
        world.record(
            "run-review",
            json!({"role":"review","head_sha":HEAD,"status":"completed","exit_code":0,
                "rendered_review_answer":answer}),
        );
        let (code, detail) = world.waits();
        assert_eq!(code == "finding_open", blocks, "{line}: {code}");
        if blocks {
            assert_eq!(detail, json!("1"), "{line}");
        }
    }
}

#[test]
fn a_recorded_round_without_a_seat_answer_has_an_unknown_count() {
    let world = World::new();
    world.record(
        "run-writer",
        json!({"reviews":[{"head":HEAD,"verdict":"REQUEST_CHANGES"}]}),
    );
    expect(&world, "finding_open", Value::Null);
}

#[test]
fn a_head_without_a_stored_review_is_missing_one_while_checks_run() {
    let mut world = World::new();
    world.checks(json!([run_report(
        1,
        "ci-gate",
        "IN_PROGRESS",
        Value::Null
    )]));
    world.accept(BASE);
    expect(&world, "review_missing", Value::Null);
}

#[test]
fn an_accepted_head_waits_for_its_running_checks() {
    let mut world = World::new();
    world.accept(HEAD);
    world.checks(json!([
        run_report(1, "ci-gate", "QUEUED", Value::Null),
        run_report(2, "lint", "COMPLETED", json!("SKIPPED")),
    ]));
    expect(&world, "checks_running", json!("1 of 2"));
    world.github.pulls[0]["head"]["nodes"][0]["commit"]["statusCheckRollup"] = Value::Null;
    expect(&world, "checks_running", json!("0 of 0"));
}

#[test]
fn a_green_accepted_head_waits_for_the_decision() {
    let mut world = World::new();
    world.accept(HEAD);
    world.set("labels", json!({"nodes":[{"name":"ready"}]}));
    world.set("reviewDecision", json!("APPROVED"));
    world.set("author", json!({"__typename":"Bot","login":"helper"}));
    expect(&world, "decision_missing", Value::Null);
    let row = world.rows().remove(0);
    assert_eq!(row["items"], json!(["plangraph:ITEM-ONE"]));
    assert_eq!(row["head"], HEAD);
    assert_eq!(row["base"], "main");
    assert_eq!(row["author"], "helper[bot]");
    assert_eq!(row["url"], "https://example.invalid/1");
    assert_eq!(row["opened_at"], "2026-12-01T00:00:00Z");
    assert_eq!(row["updated_at"], "2026-12-02T00:00:00Z");
    assert_eq!(row["queue_position"], Value::Null);
    assert_eq!(row["mergeable"], true);
    assert_eq!(row["labels"], json!(["ready"]));
    assert_eq!(row["review_decision"], "APPROVED");
}

#[test]
fn a_stored_approval_of_the_head_counts_as_its_review() {
    let mut world = World::new();
    let repo = world.home.path().to_owned();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "-qm", "base", "--allow-empty"]);
    let base = git(&["rev-parse", "HEAD"]);
    git(&["commit", "-qm", "head", "--allow-empty"]);
    let head = git(&["rev-parse", "HEAD"]);
    world.github.pulls.clear();
    world.open(1, &head);
    world.set("baseRefOid", json!(base));
    expect(&world, "review_missing", Value::Null);
    fs::create_dir_all(repo.join(".git/reviews")).unwrap();
    fs::write(
        repo.join(format!(".git/reviews/approval-{head}.txt")),
        format!(
            "BASE: {base}\nWRITER_FAMILIES: anthropic\nSEAT 1/1 verdict=PASS family=openai\nHEAD: {head}\nVERDICT: PASS\n"
        ),
    )
    .unwrap();
    expect(&world, "decision_missing", Value::Null);
}

#[test]
fn one_failed_query_leaves_only_its_pull_request_unknown() {
    let other = "3333333333333333333333333333333333333333";
    let mut world = World::new();
    world.open(2, other);
    world.accept(HEAD);
    world.accept(other);
    // The second page of the second head cannot be read.
    world.rollup(1, contexts(json!([passed(1, "ci-gate")]), Some("100")));
    let rows = world.rows();
    assert_eq!(rows[0]["waits_for"], "decision_missing");
    assert_eq!(rows[1]["waits_for"], "unknown");
    assert_eq!(rows[1]["detail"], "check runs");
    world.github.queue_answer = Some(json!({"data":null}));
    let rows = world.rows();
    assert_eq!(rows[0]["waits_for"], "unknown");
    assert_eq!(rows[0]["detail"], "merge queue");
}

#[test]
fn unreadable_review_records_leave_the_review_open() {
    let world = World::new();
    fs::remove_dir(world.home.path().join(".local/state/plangraph/runs")).unwrap();
    expect(&world, "unknown", json!("review records"));
}

#[test]
fn unknown_mergeability_is_decided_from_the_rest() {
    let mut world = World::new();
    world.set("mergeable", json!("UNKNOWN"));
    expect(&world, "review_missing", Value::Null);
    world.accept(HEAD);
    expect(&world, "decision_missing", Value::Null);
    assert_eq!(world.rows()[0]["mergeable"], Value::Null);
}

#[test]
fn keys_come_from_commit_trailers_else_from_the_body() {
    let messages = |texts: &[&str]| {
        texts
            .iter()
            .map(|&text| text.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        items(
            &messages(&["x\n\nPlan-Item: a:ONE", "Plan-Item: a:a:TWO"]),
            "Plan-Item: a:BODY"
        ),
        ["a:ONE", "a:TWO"]
    );
    assert_eq!(items(&[], "Plan-Item: a:BODY\n"), ["a:BODY"]);
    assert_eq!(
        items(
            &[],
            "Closes plangraph:WEB-DATA. See https://example.invalid/X-1 at 10:00."
        ),
        ["plangraph:WEB-DATA"]
    );
}

#[test]
fn an_unreadable_list_keeps_the_last_good_one_and_its_time() {
    let listing = Listing {
        rows: vec![json!({"number":1})],
        skipped: 2,
        incomplete: vec![],
    };
    let good = document(Ok(listing), None, SLUG, "2026-12-01T00:00:00Z");
    assert_eq!(good["last_good_at"], "2026-12-01T00:00:00Z");
    assert_eq!(good["error"], Value::Null);
    let warnings = json!([{"code":"unreadable_run_records","count":2}]);
    assert_eq!(good["warnings"], warnings);
    let mut broken = Recorded {
        queue_answer: Some(json!({})),
        ..Recorded::default()
    };
    broken.pulls.push(json!({"number":1}));
    let listing = collect(&mut broken, SLUG, Path::new("/nonexistent"), |_| {
        Ok(Reviews::default())
    });
    let failed = document(listing, Some(good), SLUG, "2026-12-01T00:02:00Z");
    assert_eq!(failed["generated_at"], "2026-12-01T00:02:00Z");
    assert_eq!(failed["last_good_at"], "2026-12-01T00:00:00Z");
    assert_eq!(failed["error"], "pull request list unavailable");
    assert_eq!(failed["pull_requests"], json!([{"number":1}]));
    assert_eq!(failed["warnings"], warnings);
    let never = document(Err("x".into()), None, SLUG, "2026-12-01T00:02:00Z");
    assert_eq!(never["pull_requests"], json!([]));
    assert_eq!(never["warnings"], json!([]));
    assert_eq!(never["last_good_at"], Value::Null);
}

#[test]
fn an_interrupted_write_leaves_the_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pull-requests.json");
    fs::write(&path, "old").unwrap();
    let interrupted = replace(&path, |file| {
        file.write_all(b"ne")?;
        Err(io::Error::other("interrupted"))
    });
    assert!(interrupted.is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    replace(&path, |file| file.write_all(b"new")).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
    }
}

#[test]
fn a_spent_time_limit_starts_no_command() {
    std::thread::spawn(|| {
        github::set_deadline(Instant::now());
        let error = github::command("gh", &["api", "rate_limit"]).unwrap_err();
        assert_eq!(error, "gh time limit reached");
    })
    .join()
    .unwrap();
}

#[test]
fn the_units_write_the_published_file_every_two_minutes() {
    let service = include_str!("../../../deploy/systemd/plangraph-pull-requests.service");
    for line in [
        "Type=oneshot",
        "EnvironmentFile=%h/.config/plangraph/render.env",
        "ExecStart=%h/.local/bin/plangraph pull-requests --out ${PLANGRAPH_OUT}/pull-requests.json",
    ] {
        assert!(service.lines().any(|actual| actual == line), "{line}");
    }
    let timer = include_str!("../../../deploy/systemd/plangraph-pull-requests.timer");
    assert!(timer.lines().any(|line| line == "OnUnitActiveSec=2min"));
}

#[path = "pull_requests_repair_tests.rs"]
mod repairs;
