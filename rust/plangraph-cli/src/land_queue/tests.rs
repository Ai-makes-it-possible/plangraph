//! The tick against stored GitHub answers, a real repository and stored review records.
mod fixture;

use fixture::{refusals, Admission, Fixture, ITEM};
use serde_json::{json, Value};
use std::fs;

const PASS: &str = "VERDICT: PASS\n";

/// A complete head: a plan item, green CI and a vote of an outside family.
fn fit(fixture: &mut Fixture, number: u64, path: &str) -> String {
    let head = fixture.pull(number, &[(path, "text\n")]);
    fixture.review(&head, "openai", PASS);
    head
}

fn receipts(fixture: &Fixture) -> Value {
    serde_json::from_slice(&fs::read(fixture.state("queued.json")).unwrap()).unwrap()
}

#[test]
fn a_gate_path_or_renamed_test_needs_the_sentence() {
    let mut fixture = Fixture::new();
    let renamed = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn keeps() {}\n    #[test]\n    fn other() {}\n}\n";
    let files = [
        ("deploy/unit.service", "[Service]\nNice=1\n"),
        ("rust/demo/src/lib.rs", renamed),
    ];
    for number in [1, 2, 3] {
        fixture.pull_with(
            number,
            &files,
            &format!("change {number}\n\nPlan-Item: {ITEM}\nWriter: claude-sonnet-5-6\n"),
        );
    }
    let heads: Vec<String> = fixture
        .forge
        .pulls
        .iter()
        .map(|pull| pull["headRefOid"].as_str().unwrap().to_owned())
        .collect();
    fixture.review(&heads[0], "openai", PASS);
    let partial = format!("NO-CHECK-WEAKENED: tests::also\n{PASS}");
    fixture.review(&heads[1], "openai", &partial);
    let complete = format!("NO-CHECK-WEAKENED: deploy/unit.service, `tests::also`\n{PASS}");
    fixture.review(&heads[2], "openai", &complete);

    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["gate-sentence"], "{record}");
    assert_eq!(refusals(&record, 2), ["gate-sentence"], "{record}");
    assert!(refusals(&record, 3).is_empty(), "{record}");
    assert_eq!(fixture.asked(), [3]);
}

#[test]
fn a_fourth_code_pull_request_waits_and_a_spec_one_does_not() {
    let mut fixture = Fixture::new();
    for number in 1..=4 {
        fit(&mut fixture, number, &format!("src/{number}.txt"));
    }
    fit(&mut fixture, 5, "docs/specs/DEMO.md");
    fixture.forge.queue = vec![1, 2, 3];
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 4), ["queue-full"], "{record}");
    assert!(refusals(&record, 5).is_empty(), "{record}");
    assert_eq!(fixture.asked(), [5]);

    // Two code entries and two fit heads: two ticks that overlap send exactly one.
    let mut fixture = Fixture::new();
    for number in 1..=4 {
        fit(&mut fixture, number, &format!("src/{number}.txt"));
    }
    fixture.forge.queue = vec![1, 2];
    fs::create_dir_all(fixture.state("")).unwrap();
    let held = crate::atomic::lock(&fixture.state("tick")).unwrap();
    assert!(
        fixture.run(true).is_none(),
        "a second tick wrote beside the first"
    );
    assert!(fixture.asked().is_empty() && !fixture.state("last.json").exists());
    drop(held);
    let record = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [3], "{record}");
    assert_eq!(refusals(&record, 4), ["queue-full"], "{record}");
}

#[test]
fn the_complete_head_is_queued_once_also_after_a_restart() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 1, "src/a.txt");

    // Cut off before the mutation: the next tick starts again.
    fixture.admission = Admission::DiesBefore;
    fixture.run(true).unwrap();
    assert_eq!(receipts(&fixture)[0]["state"], "checking");
    fixture.admission = Admission::Queues;
    let record = fixture.run(true).unwrap();
    assert_eq!(record["pulls"][0]["queued"], true, "{record}");
    assert_eq!(fixture.asked(), [1, 1]);
    assert_eq!(
        receipts(&fixture)[0],
        json!({"pr": 1, "head": head, "at": 1000, "state": "sent"})
    );

    // In the queue: nothing to send.
    fixture.forge.queue = vec![1];
    let record = fixture.run(true).unwrap();
    assert!(refusals(&record, 1).is_empty(), "{record}");
    assert_eq!(fixture.asked(), [1, 1]);

    // Gone from the queue: only the receipt is left, and it is not sent again.
    fixture.forge.queue.clear();
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["queued-before"], "{record}");
    assert_eq!(fixture.asked(), [1, 1]);

    // Cut off after the mutation may have left: the queue is read, nothing is sent.
    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/a.txt");
    fixture.admission = Admission::DiesAfter;
    let record = fixture.run(true).unwrap();
    assert_eq!(record["unreadable"], json!(["enqueue"]), "{record}");
    fixture.admission = Admission::Queues;
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["queued-before"], "{record}");
    assert_eq!(fixture.asked(), [1]);
}

#[test]
fn an_unreadable_source_queues_nothing() {
    type Break = fn(&mut Fixture);
    let cases: [(&str, Break); 8] = [
        ("pull-requests", |f| f.forge.broken = Some("pull-requests")),
        ("merge-queue", |f| f.forge.broken = Some("merge-queue")),
        ("required-checks", |f| {
            f.forge.broken = Some("required-checks")
        }),
        ("keeper-items", |f| f.keeper_away = true),
        ("run-records", |f| {
            fs::remove_dir_all(f.home().join(".local/state/plangraph/runs")).unwrap()
        }),
        ("main-state", |f| f.unknown_main = true),
        ("queued-json", |f| {
            fs::create_dir_all(f.state("")).unwrap();
            fs::write(f.state("queued.json"), "[{").unwrap();
        }),
        ("gate-paths", |f| {
            // The tip holds no gate table.
            f.remove_gate_table()
        }),
    ];
    for (name, breaks) in cases {
        let mut fixture = Fixture::new();
        fit(&mut fixture, 1, "src/a.txt");
        breaks(&mut fixture);
        let record = fixture.run(true).unwrap();
        assert_eq!(record["unreadable"], json!([name]), "{record}");
        assert_eq!(record["pulls"], json!([]), "an unread source is no verdict");
        assert!(fixture.asked().is_empty(), "{name}");
    }
}

#[test]
fn an_unreadable_head_is_refused_alone() {
    let mut fixture = Fixture::new();
    let damaged = fit(&mut fixture, 1, "src/a.txt");
    fit(&mut fixture, 2, "src/b.txt");
    let dir = fixture.home().join(".local/state/plangraph/runs/cut");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("record.json"),
        format!("{{\"head_sha\":\"{damaged}\",\"ro"),
    )
    .unwrap();
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["unreadable"], "{record}");
    assert_eq!(fixture.asked(), [2]);
}

#[test]
fn the_shadow_enqueues_nothing_and_logs_the_same_judgement() {
    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/a.txt");
    fit(&mut fixture, 2, "src/b.txt");
    fixture.pull(3, &[("src/c.txt", "c\n")]);
    fixture.forge.queue = vec![2];
    let record = fixture.run(false).unwrap();
    assert_eq!(record["mode"], "shadow");
    assert_eq!(fixture.asked(), [1, 2]);
    assert!(fixture
        .calls
        .iter()
        .all(|args| !args.iter().any(|arg| arg == "--apply")));
    assert!(
        !fixture.state("queued.json").exists(),
        "the shadow wrote a receipt"
    );
    assert_eq!(record["pulls"][1]["in_queue"], true, "{record}");
    assert_eq!(refusals(&record, 3), ["no-vote"], "{record}");
    let log = fs::read_to_string(fixture.state("shadow.jsonl")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(log.trim()).unwrap(), record);

    // A refusal of the deployment guard is a refusal of the head, and leaves no `sent`.
    fixture.admission = Admission::Refuses;
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["deploy"], "{record}");
    assert_eq!(record["unreadable"], json!([]));
    assert_eq!(receipts(&fixture)[0]["state"], "checking");
}

#[test]
fn a_main_that_moved_on_is_fetched_before_the_guard() {
    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/a.txt");
    fixture.advance_main();
    // Admission itself requires the judged tip in the checkout.
    let record = fixture.run(true).unwrap();
    assert_eq!(fixture.asked(), [1], "{record}");

    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/a.txt");
    fixture.tip = "1".repeat(40);
    let record = fixture.run(true).unwrap();
    assert_eq!(
        record["unreadable"],
        json!(["main-not-fetched"]),
        "{record}"
    );
    assert_eq!(record["pulls"], json!([]));
    assert!(fixture.asked().is_empty() && !fixture.state("queued.json").exists());
}

#[test]
fn only_a_whole_review_or_its_stored_approval_votes() {
    let mut fixture = Fixture::new();
    let part = fixture.pull(1, &[("src/a.txt", "a\n")]);
    let approved = fixture.pull(2, &[("src/b.txt", "b\n")]);
    for head in [&part, &approved] {
        fixture.record(
            json!({"role": "review", "status": "completed", "exit_code": 0,
            "head_sha": head, "chosen_leg": {"family": "openai"}, "stdout_tail": PASS,
            "review_group": {"head": head, "index": 1}}),
        );
    }
    let checkout = fixture.checkout();
    let reviews = checkout.join(".git/reviews");
    fs::create_dir_all(&reviews).unwrap();
    // The approval of the whole review of the second head.
    let tip = fixture.tip.clone();
    fs::write(
        reviews.join(format!("approval-{approved}.txt")),
        format!("BASE: {tip}\nWRITER_FAMILIES: claude\nSEAT 1/1 run=r family=openai verdict=PASS\nHEAD: {approved}\nVERDICT: PASS\n"),
    )
    .unwrap();
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["no-vote"], "{record}");
    assert!(refusals(&record, 2).is_empty(), "{record}");
}
