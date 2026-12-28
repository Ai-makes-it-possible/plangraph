//! The tick against stored GitHub answers, a real repository and stored review records.
pub(super) mod fixture;

use fixture::{forge::MergeRun, refusals, seat, Admission, Fixture, ITEM};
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

/// Space-separated attestations cover bare removed tests and refuse unlisted entries.
#[test]
fn space_separated_guard_entries_must_name_the_actual_changes() {
    use super::judge::{sentences, Facts, Listed, LostTest, Place, Votes, Work};
    let listed = Listed {
        base_is_main: true,
        ..Listed::default()
    };
    let known = [(ITEM.into(), None)].into();
    for (extra, expected) in [
        ("", &[][..]),
        (" unknown_entry", &["gate-sentence"][..]),
        (" src/unknown.rs", &["gate-sentence"][..]),
    ] {
        let answer = format!("NO-CHECK-WEAKENED: deploy/unit.service also{extra}\n{PASS}");
        assert!(pg_worker_core::landing_vote::valid_answer(
            &answer,
            "fixture-head"
        ));
        let facts = Facts {
            head: Work {
                keys: vec![ITEM.into()],
                gate_paths: vec!["deploy/unit.service".into()],
                lost_tests: vec![LostTest {
                    path: "rust/demo/src/lib.rs".into(),
                    name: "also".into(),
                }],
                votes: Votes {
                    counting: true,
                    sentences: sentences(&answer),
                    ..Votes::default()
                },
                ..Work::default()
            },
            ci_green: true,
            ..Facts::default()
        };
        assert_eq!(
            super::judge::judge(&listed, &facts, Place::default(), &known),
            expected,
            "{answer}"
        );
    }
}

/// A rendered pass cannot conceal a conflicting decision in the serving tail.
#[test]
fn contradictory_answer_forms_supply_no_queue_vote() {
    let mut fixture = Fixture::new();
    for (number, tail) in [(1, "VERDICT: REJECT"), (2, PASS), (3, "VERDICT: FIX")] {
        let head = fixture.pull(number, &[(&format!("src/{number}.txt"), "fixture\n")]);
        let mut record = seat(&head, "openai", tail);
        record["rendered_review_answer"] = json!(PASS);
        fixture.record(record);
    }
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["unreadable"], "{record}");
    assert!(record["pulls"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("run-1"));
    assert!(refusals(&record, 2).is_empty(), "{record}");
    assert_eq!(refusals(&record, 3), ["no-vote"], "{record}");
    assert_eq!(fixture.asked(), [2]);
}

#[test]
fn a_clean_vote_cannot_erase_a_completed_reviews_dissent() {
    for batch in [false, true] {
        let mut fixture = Fixture::new();
        let mut expected = Vec::new();
        for (number, bad) in [
            (1, json!("HIGH: unguarded path\nVERDICT: REQUEST_CHANGES")),
            (2, json!("VERDICT: REJECT")),
            (3, json!({"unreadable": true})),
        ] {
            let head = fit(&mut fixture, number, &format!("src/{number}.txt"));
            let run = format!("run-{}", number * 2);
            let mut dissent = seat(&head, "google", PASS);
            dissent["run_id"] = json!(run);
            dissent["attempts"] = json!([{"status":"completed","stdout_tail":bad}]);
            dissent["rendered_review_answer"] = if number == 3 {
                json!("HIGH: missing fixture evidence\nVERDICT: PASS")
            } else {
                json!(PASS)
            };
            if batch {
                dissent["native_writer_run"] = json!("run-writer");
                dissent["item_keys"] = json!([ITEM]);
            }
            fixture.record(dissent);
            expected.push((head, run));
        }
        let tick = fixture.run(true).unwrap();
        assert!(fixture.asked().is_empty(), "{tick}");
        for (index, (head, run)) in expected.into_iter().enumerate() {
            assert_eq!(refusals(&tick, index as u64 + 1), ["unreadable"], "{tick}");
            assert!(
                tick["pulls"][index]["detail"]
                    .as_str()
                    .unwrap()
                    .contains(&run),
                "{tick}"
            );
            let result = pg_worker_core::landing_vote::independent_dissent(
                &fixture.home().join(".local/state/plangraph/runs"),
                &head,
                &["anthropic".into()],
                &crate::test_python::command,
            );
            let expected = format!("completed independent review {run} ");
            assert!(
                matches!(&result, Ok(Some(id)) if id.starts_with(&expected))
                    || matches!(&result, Err(error) if error.to_string().contains(&run)),
                "{result:?}"
            );
        }
    }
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
    fixture.forge.runs.insert(1, MergeRun::placed(9));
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
    fixture.advance_main();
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
    assert!(!fixture.state("last.json").exists());
    assert!(!fixture.state("checks.json").exists());

    // A refusal of the deployment guard is a refusal of the head, and leaves no `sent`.
    fixture.admission = Admission::Refuses;
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["deploy"], "{record}");
    assert_eq!(record["unreadable"], json!([]));
    assert_eq!(receipts(&fixture)[0]["state"], "checking");
    assert_eq!(record["pulls"][2]["refusal_since"]["no-vote"], fixture.now);
}

/// The live tick starts its own refusal clock after a shadow observation.
#[test]
fn shadow_refusals_do_not_set_live_refusal_times() {
    let mut fixture = Fixture::new();
    fixture.pull(1, &[("src/first.txt", "first\n")]);
    assert_eq!(
        fixture.run(false).unwrap()["pulls"][0]["refusal_since"]["no-vote"],
        fixture.now
    );
    fixture.now += 60;
    assert_eq!(
        fixture.run(true).unwrap()["pulls"][0]["refusal_since"]["no-vote"],
        fixture.now
    );
}

/// A shadow tick between live ticks preserves the first refusal times.
#[test]
fn live_refusals_survive_a_shadow_tick() {
    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/queued.txt");
    fixture.pull(2, &[("src/unreviewed.txt", "unreviewed\n")]);
    fixture.run(true).unwrap();
    fixture.now += 60;
    let first = fixture.run(true).unwrap();
    assert_eq!(refusals(&first, 1), ["queued-before"]);
    assert_eq!(refusals(&first, 2), ["no-vote"]);
    let last = fs::read(fixture.state("last.json")).unwrap();
    fixture.now += 60;
    fixture.run(false).unwrap();
    assert_eq!(fs::read(fixture.state("last.json")).unwrap(), last);
    fixture.now += 60;
    let next = fixture.run(true).unwrap();
    for (index, reason) in [(0, "queued-before"), (1, "no-vote")] {
        assert!(first["pulls"][index]["refusal_since"][reason].is_i64());
        assert_eq!(
            next["pulls"][index]["refusal_since"][reason],
            first["pulls"][index]["refusal_since"][reason]
        );
    }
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
    let tip = fixture.tip.clone();
    crate::review::gate::publish_split(&fixture.checkout(), &tip, &approved);
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["no-vote"], "{record}");
    assert!(refusals(&record, 2).is_empty(), "{record}");
}

/// The refusals of a green head whose only review record is `seat` changed by `change`.
fn refused_with(change: impl FnOnce(&mut Value)) -> Vec<String> {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/a.txt", "a\n")]);
    let mut record = seat(&head, "openai", PASS);
    change(&mut record);
    fixture.record(record);
    let record = fixture.run(true).unwrap();
    refusals(&record, 1)
}

#[test]
fn a_request_for_changes_votes_only_with_named_findings_and_no_high() {
    for (answer, expected) in [
        ("VERDICT: REQUEST_CHANGES\n", vec!["no-vote"]),
        ("MED src/a.txt:1 - slow\nVERDICT: REQUEST_CHANGES\n", vec![]),
        (
            "HIGH src/a.txt:1 - broken\nVERDICT: REQUEST_CHANGES\n",
            vec!["no-vote", "high"],
        ),
    ] {
        let found = refused_with(|record| record["stdout_tail"] = json!(answer));
        assert_eq!(found, expected, "{answer}");
    }
}

#[test]
fn a_shadow_review_is_no_vote() {
    let found = refused_with(|record| record["review_shadow_for"] = record["head_sha"].clone());
    assert_eq!(found, ["no-vote"]);
}

#[test]
fn an_origin_or_overflow_copy_is_no_vote() {
    for copy in ["origin_receipt", "overflow_remote"] {
        let found = refused_with(|record| record[copy] = json!(true));
        assert_eq!(found, ["no-vote"], "{copy}");
    }
}

#[test]
fn an_unwitnessed_served_family_is_no_vote() {
    for served in [json!("unwitnessed"), json!("unknown"), json!(null)] {
        let found = refused_with(|record| record["served_family"] = served.clone());
        assert_eq!(found, ["no-vote"], "{served}");
    }
    let found = refused_with(|record| {
        record.as_object_mut().unwrap().remove("served_family");
    });
    assert_eq!(found, ["no-vote"], "the declared leg stood in");
}

#[test]
fn a_served_writer_family_is_no_vote_whatever_the_leg_declares() {
    let found = refused_with(|record| record["served_family"] = json!("anthropic"));
    assert_eq!(found, ["no-vote"]);
}

/// An ordinary approval records the declared leg of each seat, which is no witness.
#[test]
fn an_ordinary_approval_does_not_vote_for_the_declared_leg() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/a.txt", "a\n")]);
    let mut record = seat(&head, "openai", PASS);
    record["served_family"] = json!("unwitnessed");
    fixture.record(record);
    let reviews = fixture.checkout().join(".git/reviews");
    fs::create_dir_all(&reviews).unwrap();
    let tip = fixture.tip.clone();
    fs::write(
        reviews.join(format!("approval-{head}.txt")),
        format!("BASE: {tip}\nWRITER_FAMILIES: claude\nSEAT 1/1 run=r family=openai verdict=PASS\nHEAD: {head}\nVERDICT: PASS\n"),
    )
    .unwrap();
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["no-vote"], "{record}");
}

#[test]
fn a_sent_receipt_that_cannot_be_written_sends_nothing_and_keeps_no_trace() {
    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/a.txt");
    fit(&mut fixture, 2, "src/b.txt");
    fixture.admission = Admission::ReceiptFails;
    let record = fixture.run(true).unwrap();
    assert_eq!(record["unreadable"], json!(["queued-json"]), "{record}");
    assert_eq!(record["pulls"][0]["queued"], false, "{record}");
    assert_eq!(
        fixture.asked(),
        [1],
        "a later head was sent without receipts"
    );
    assert_eq!(receipts(&fixture)[0]["state"], "checking");
    fixture.admission = Admission::Queues;
    let record = fixture.run(true).unwrap();
    assert!(refusals(&record, 1).is_empty(), "{record}");
    assert_eq!(fixture.asked(), [1, 1, 2]);
}

#[test]
fn a_receipt_that_was_not_written_is_not_remembered() {
    let root = tempfile::tempdir().unwrap();
    let mut held = super::state::Receipts::read(root.path()).unwrap();
    fs::create_dir(root.path().join("queued.json")).unwrap();
    assert!(held.set(1, "head", 1, super::state::Sent::Sent).is_err());
    assert!(!held.sent(1, "head"));
}

#[test]
fn the_shadow_log_keeps_to_its_own_file_and_whole_lines() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let log = dir.join("shadow.jsonl");
    fs::write(&log, "{\"torn").unwrap();
    super::state::publish(dir, &json!({"at": 1}), Some(&json!({"at": 1}))).unwrap();
    assert_eq!(fs::read_to_string(&log).unwrap(), "{\"torn\n{\"at\":1}\n");

    fs::remove_file(&log).unwrap();
    let other = dir.join("other");
    fs::write(&other, "kept").unwrap();
    std::os::unix::fs::symlink(&other, &log).unwrap();
    assert!(super::state::publish(dir, &json!({"at": 2}), Some(&json!({"at": 2}))).is_err());
    assert_eq!(fs::read_to_string(&other).unwrap(), "kept");
}

#[test]
fn unreadable_writer_families_queue_nothing() {
    let mut fixture = Fixture::new();
    fit(&mut fixture, 1, "src/a.txt");
    fixture.python_broken = true;
    let record = fixture.run(true).unwrap();
    assert_eq!(record["unreadable"], json!(["writer-families"]), "{record}");
    assert_eq!(record["pulls"], json!([]));
    assert!(fixture.asked().is_empty());
}

#[test]
fn a_range_with_long_messages_is_still_read() {
    let mut fixture = Fixture::new();
    let message = format!(
        "change\n\n{}\n\nPlan-Item: {ITEM}\nWriter: claude-sonnet-5-6\n",
        "a line of a long report\n".repeat(50_000)
    );
    let head = fixture.pull_with(1, &[("src/a.txt", "a\n")], &message);
    fixture.review(&head, "openai", PASS);
    let record = fixture.run(true).unwrap();
    assert!(refusals(&record, 1).is_empty(), "{record}");
}

/// A later answer can land after abstention. Unselected dissent still blocks its head.
#[test]
fn stored_review_rule_queue_retries_an_unanswered_head() {
    let mut fixture = Fixture::new();
    for (number, family, answer) in [
        (1, "google", "FILES READ: src/1.txt"),
        (2, "google", "HIGH: missing test"),
        (3, "anthropic", "VERDICT: FAIL"),
    ] {
        let head = fixture.pull(number, &[(&format!("src/{number}.txt"), "text\n")]);
        let mut row = seat(&head, family, answer);
        row["native_writer_run"] = json!("run-other");
        row["item_keys"] = json!([ITEM]);
        fixture.record(row);
        fixture.review(&head, "openai", PASS);
    }
    let tick = fixture.run(true).unwrap();
    assert!(refusals(&tick, 1).is_empty(), "{tick}");
    assert!(!refusals(&tick, 2).is_empty(), "{tick}");
    assert!(refusals(&tick, 3).is_empty(), "{tick}");
    assert_eq!(fixture.asked(), [1, 3]);
}
