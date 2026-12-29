use super::*;
use crate::land_queue::tests::fixture::{
    forge::MergeRun, refusals, Admission, Fixture, ITEM, SLUG,
};
use std::path::PathBuf;

fn fit(fixture: &mut Fixture, number: u64) -> String {
    let head = fixture.pull(number, &[(&format!("src/{number}.txt"), "fixture\n")]);
    fixture.review(&head, "openai", "VERDICT: PASS");
    fixture.forge.details.insert(number, json!({
        "number":number,"state":"open","merged":false,"draft":false,
        "head":{"sha":head,"repo":{"full_name":SLUG}},"base":{"ref":"main","repo":{"full_name":SLUG}}
    }));
    head
}

fn hand_over(fixture: &Fixture, number: u64, head: &str, start_given: bool) -> PathBuf {
    receipt(
        fixture,
        "run-batch",
        number,
        head,
        start_given,
        "2026-12-26T12:00:00Z",
    )
}

fn receipt(
    fixture: &Fixture,
    run: &str,
    number: u64,
    head: &str,
    start_given: bool,
    time: &str,
) -> PathBuf {
    let state = fixture.home().join(".local/state/plangraph");
    let item = json!({"key":ITEM,"revision":"r1"});
    let dir = state.join("runs").join(run);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("record.json"),
        json!({
            "run_id":run,"role":"implement","status":"completed","host":"fixture-origin",
            "origin_receipt":true,"final_head":head
        })
        .to_string(),
    )
    .unwrap();
    let mut receipt = json!({
        "schema":1,"batch_id":"pick-fixture","writer_run_id":run,"repository":SLUG,
        "items":[item],"time":time,"attempt":1,"state":"handed over",
        "number":number,"reviewed_head":head,"ci":{"run":17,"attempt":2},
        "since":time
    });
    chain_record::import(
        &state,
        run,
        "fixture-origin",
        "landing.json",
        &receipt,
        false,
    )
    .unwrap();
    if start_given {
        receipt["state"] = json!("picked");
        for (key, value) in [
            ("wish", json!("demo:WISH-EXAMPLE")),
            ("card_digest", json!("fixture-card")),
            ("brief_digest", json!("fixture-brief")),
            ("start_given_by", json!("operator")),
            ("created", json!("2026-12-26T12:00:00Z")),
            ("expires", json!("2026-12-26T13:00:00Z")),
        ] {
            receipt[key] = value;
        }
        chain_record::import(&state, run, "fixture-origin", "pick.json", &receipt, false).unwrap();
    }
    dir.join("chain/landing-queue.json")
}

#[test]
fn duplicate_handovers_settle_individually_and_leave_other_pulls_eligible() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 1);
    let other = fit(&mut fixture, 2);
    let old = hand_over(&fixture, 1, &head, true);
    let new = receipt(
        &fixture,
        "run-followup",
        1,
        &head,
        true,
        "2026-12-26T12:01:00Z",
    );
    receipt(
        &fixture,
        "run-other",
        2,
        &other,
        true,
        "2026-12-26T12:00:00Z",
    );
    fixture.forge.queue.push(1);
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(tick["unreadable"], json!([]));
    assert_eq!(run_record(&old)["reason"], "superseded");
    assert_eq!(run_record(&new)["state"], "queued");
    assert!(fixture
        .calls
        .iter()
        .any(|args| args.windows(2).any(|pair| pair == ["--pr", "2"])
            && args.iter().any(|arg| arg == "--apply")));
}

/// A blocked replacement still allows two live observations to retire the previous handover.
#[test]
fn a_nonselected_live_handover_ends_while_its_replacement_is_blocked() {
    for selection in [Selection::None, Selection::Pull(1), Selection::Batches] {
        let mut fixture = Fixture::new();
        let old = fit(&mut fixture, 1);
        let prior = hand_over(&fixture, 1, &old, true);
        fixture.forge.pulls.clear();
        let new = fixture.pull(1, &[("src/replacement.txt", "replacement\n")]);
        fixture.review(&new, "openai", "VERDICT: PASS");
        fixture.forge.details.get_mut(&1).unwrap()["head"]["sha"] = json!(new);
        assert_ne!(old, new);
        let active = receipt(&fixture, "run-new", 1, &new, true, "2026-12-26T13:00:00Z");
        fixture.admission = Admission::Refuses;

        let first = fixture.run_selected(true, selection, false).unwrap();
        assert_eq!(refusals(&first, 1), ["deploy"]);
        assert!(!prior.exists());
        fixture.now += 60;
        let second = fixture.run_selected(true, selection, false).unwrap();
        assert_eq!(refusals(&second, 1), ["deploy"]);
        let ended = run_record(&prior);
        assert_eq!(ended["state"], "ended");
        assert_eq!(ended["reviewed_head"], old);
        assert_eq!(ended["replacement_head"], new);
        assert!(!active.exists());
    }
}

#[test]
fn a_duplicate_handover_survives_when_its_head_returns_between_reads() {
    let mut fixture = Fixture::new();
    let old = fit(&mut fixture, 1);
    let prior = hand_over(&fixture, 1, &old, true);
    let original = fixture.forge.details[&1].clone();
    let pulls = std::mem::take(&mut fixture.forge.pulls);
    let new = fixture.pull(1, &[("src/replacement.txt", "replacement\n")]);
    fixture.review(&new, "openai", "VERDICT: PASS");
    fixture.forge.details.get_mut(&1).unwrap()["head"]["sha"] = json!(new);
    let replacement = fixture.forge.details[&1].clone();
    assert_ne!(old, new);
    receipt(&fixture, "run-new", 1, &new, true, "2026-12-26T13:00:00Z");
    fixture.admission = Admission::Refuses;
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert!(!prior.exists());

    fixture.now += 60;
    fixture.calls.clear();
    fixture.forge.pulls = pulls;
    fixture.forge.detail_once.insert(1, replacement);
    fixture.forge.details.insert(1, original);
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert!(!prior.exists(), "{tick}");
    assert_eq!(tick["pulls"][0]["head"], old, "{tick}");
    assert_eq!(applied(&fixture), [1]);
}

fn run_record(path: &std::path::Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Save a witnessed batch vote from the fixture writer's host.
fn batch_vote(fixture: &Fixture, run: &str, head: &str) {
    let state = fixture.home().join(".local/state/plangraph");
    let review = format!("{run}review");
    let directory = state.join("runs").join(&review);
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("record.json"),
        json!({
            "run_id":review,"role":"review","native_writer_run":run,"item_keys":[ITEM],
            "host":"fixture-origin","status":"completed","exit_code":0,"head_sha":head,
            "served_family":"openai","served_model":"gpt-6.2-sol","witness_kind":"native_harness",
            "stdout_tail":"VERDICT: ACCEPT",
        })
        .to_string(),
    )
    .unwrap();
    let vote = json!({
        "schema":1,"batch_id":"pick-fixture","writer_run_id":run,"repository":SLUG,
        "items":[{"key":ITEM,"revision":"r1"}],"time":"2026-12-26T12:00:00Z","attempt":1,
        "state":"accepted","head":head,"basis":{"head":head,"base":fixture.tip},
        "writer_families":["anthropic"],"waiting":[],"witnesses":{(review.as_str()):"witnessed"},
        "seats":[{"computer":"fixture-origin","run_id":review,"served_family":"openai",
            "served_model":"gpt-6.2-sol","from":fixture.tip,"through":head,"verdict":"ACCEPT",
            "high":0,"med":0,"low":0,"guarded_paths":""}]
    });
    chain_record::import(&state, run, "fixture-origin", "vote.json", &vote, false).unwrap();
}

#[test]
fn only_the_named_pull_request_is_queued() {
    let mut fixture = Fixture::new();
    let roster: Vec<_> = (1..=4).map(|number| fit(&mut fixture, number)).collect();
    let path = hand_over(&fixture, 4, &roster[3], true);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let act: Vec<_> = fixture
        .calls
        .iter()
        .zip(fixture.asked())
        .filter_map(|(args, pr)| args.iter().any(|arg| arg == "--apply").then_some(pr))
        .collect();
    assert_eq!(act, [4]);
    assert!(
        !path.exists(),
        "the mutation fixture did not add the entry to the forge yet"
    );
    fixture.forge.queue.push(4);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path)["state"], "queued");
}

/// A batch vote needs its own handover in every queueing mode.
#[test]
fn batch_vote_requires_the_same_run_head_and_pull() {
    for selection in [Selection::None, Selection::Pull(1), Selection::Batches] {
        for case in ["missing", "other-run", "other-head", "other-pr", "exact"] {
            let mut fixture = Fixture::new();
            let head = fixture.pull(1, &[("src/batch.txt", "batch\n")]);
            let ordinary = fit(&mut fixture, 2);
            let other_run = if case == "other-run" {
                "run-other"
            } else {
                "run-batch"
            };
            let state = fixture.home().join(".local/state/plangraph");
            let dir = state.join("runs/run-batch");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("record.json"),
                json!({
                    "run_id":"run-batch","role":"implement","status":"completed",
                    "host":"fixture-origin","final_head":head,"origin_receipt":true
                })
                .to_string(),
            )
            .unwrap();
            if case != "missing" {
                let pr = if case == "other-pr" { 2 } else { 1 };
                let handover_head = if case == "other-head" {
                    &ordinary
                } else {
                    &head
                };
                receipt(
                    &fixture,
                    other_run,
                    pr,
                    handover_head,
                    true,
                    "2026-12-26T12:00:00Z",
                );
                if case == "other-head" {
                    let writer = dir.join("record.json");
                    let mut record = run_record(&writer);
                    record["final_head"] = json!(head);
                    fs::write(writer, record.to_string()).unwrap();
                }
            }
            fixture.forge.details.insert(1, json!({
                "number":1,"state":"open","merged":false,"draft":false,
                "head":{"sha":head,"repo":{"full_name":SLUG}},"base":{"ref":"main","repo":{"full_name":SLUG}}
            }));
            batch_vote(&fixture, "run-batch", &head);
            let tick = fixture.run_selected(true, selection, false).unwrap();
            let applied: Vec<_> = fixture
                .calls
                .iter()
                .zip(fixture.asked())
                .filter_map(|(args, pr)| args.iter().any(|arg| arg == "--apply").then_some(pr))
                .collect();
            assert_eq!(
                applied.contains(&1),
                case == "exact",
                "{selection:?} {case}: {tick}"
            );
            if selection == Selection::None && case == "missing" {
                assert!(applied.contains(&2), "{tick}");
            }
        }
    }
}

/// A directly started worker's handover remains available in shadow until a pick is supplied.
#[test]
fn handover_without_a_pick_stays_in_shadow() {
    let mut unpicked = Fixture::new();
    let head = fit(&mut unpicked, 1);
    let out = hand_over(&unpicked, 1, &head, false);
    let landing = out.with_file_name("landing.json");
    let stored = run_record(&landing);
    unpicked.run(false).unwrap();
    assert!(!out.exists());
    assert_eq!(run_record(&landing), stored);
    let tick = unpicked
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let row = &tick["pulls"][0];
    assert_eq!(row["head"], head);
    assert_eq!(row["act"], false);
    assert_eq!(row["queued"], false);
    assert_eq!(row["refusals"], json!(["missing-pick"]));
    assert_eq!(run_record(&landing), stored);
    assert!(unpicked
        .calls
        .iter()
        .all(|args| !args.iter().any(|arg| arg == "--apply")));
    assert!(!out.exists());

    for draft in [true, false] {
        unpicked.forge.details.get_mut(&1).unwrap()["draft"] = json!(draft);
        let tick = unpicked
            .run_selected(true, Selection::Pull(1), false)
            .unwrap();
        assert_eq!(refusals(&tick, 1), ["draft"]);
    }
    assert!(applied(&unpicked).is_empty());
}

/// A stale answer pauses admission, while two consecutive moves end the handover permanently.
#[test]
fn a_moved_handover_ends_after_two_ticks_and_needs_a_new_handover() {
    for selection in [Selection::None, Selection::Pull(1), Selection::Batches] {
        let mut fixture = Fixture::new();
        let old = fit(&mut fixture, 1);
        let path = hand_over(&fixture, 1, &old, true);
        let original = std::mem::take(&mut fixture.forge.pulls);
        let new = fixture.pull(1, &[("src/new.txt", "new fixture\n")]);
        fixture.review(&new, "openai", "VERDICT: PASS");
        let replacement = fixture.forge.pulls.clone();
        let tick = |fixture: &mut Fixture, head: &str, pulls: &[Value]| {
            fixture.now += 60;
            fixture.forge.pulls = pulls.to_vec();
            fixture.forge.details.get_mut(&1).unwrap()["head"]["sha"] = json!(head);
            fixture.run_selected(true, selection, false).unwrap()
        };

        let moved = tick(&mut fixture, &new, &original);
        assert_eq!(refusals(&moved, 1), ["head-moved"]);
        assert!(!path.exists());
        assert!(applied(&fixture).is_empty());

        // A good tick breaks the streak. Keep it out of the queue while the next move is tested.
        fixture.admission = Admission::Refuses;
        let returned = tick(&mut fixture, &old, &original);
        assert_eq!(refusals(&returned, 1), ["deploy"]);
        assert_eq!(applied(&fixture), [1]);
        fixture.calls.clear();
        assert!(!path.exists());

        fixture.admission = Admission::Queues;
        let moved = tick(&mut fixture, &new, &replacement);
        assert_eq!(refusals(&moved, 1), ["head-moved"]);
        assert!(!path.exists());
        assert!(applied(&fixture).is_empty());
        let divergent = "f".repeat(40);
        for head in [&divergent, &new] {
            assert_eq!(
                refusals(&tick(&mut fixture, head, &replacement), 1),
                ["head-moved"]
            );
            assert!(!path.exists());
        }
        assert_eq!(
            refusals(&tick(&mut fixture, &new, &replacement), 1),
            ["head-moved"]
        );
        let ended = run_record(&path);
        assert_eq!(ended["state"], "ended");
        assert_eq!(ended["reviewed_head"], old);
        assert_eq!(ended["replacement_head"], new);
        batch_vote(&fixture, "run-batch", &old);
        assert_eq!(
            refusals(&tick(&mut fixture, &old, &original), 1),
            ["missing-handover"]
        );
        assert_eq!(run_record(&path), ended);
        assert!(applied(&fixture).is_empty());

        receipt(&fixture, "run-new", 1, &old, true, "2026-12-26T13:00:00Z");
        batch_vote(&fixture, "run-new", &old);
        tick(&mut fixture, &old, &original);
        assert_eq!(applied(&fixture), [1]);
        assert_eq!(run_record(&path), ended);
    }
}

/// An ended handover gives no authority over a newer head or a different run.
#[test]
fn an_ended_handover_does_not_displace_the_live_one_or_block_an_ordinary_vote() {
    for selection in [Selection::None, Selection::Pull(1), Selection::Batches] {
        let mut fixture = Fixture::new();
        let old = fit(&mut fixture, 1);
        let path = hand_over(&fixture, 1, &old, true);
        let original = std::mem::take(&mut fixture.forge.pulls);
        let new = fixture.pull(1, &[("src/replacement.txt", "replacement fixture\n")]);
        fixture.review(&new, "openai", "VERDICT: PASS");
        fixture.forge.details.get_mut(&1).unwrap()["head"]["sha"] = json!(new);
        for _ in 0..2 {
            let moved = fixture.run_selected(true, selection, false).unwrap();
            assert_eq!(refusals(&moved, 1), ["head-moved"]);
        }
        let ended = run_record(&path);
        assert_eq!(ended["state"], "ended");

        fixture.admission = Admission::Refuses;
        let ordinary = fixture.run_selected(true, selection, false).unwrap();
        assert_eq!(ordinary["pulls"][0]["head"], new);
        assert_eq!(refusals(&ordinary, 1), ["deploy"]);
        assert_eq!(
            applied(&fixture).contains(&1),
            selection != Selection::Batches
        );
        fixture.calls.clear();

        let successor = receipt(&fixture, "run-new", 1, &new, true, "2026-12-26T13:00:00Z");
        fixture.forge.pulls = original;
        fixture.forge.details.get_mut(&1).unwrap()["head"]["sha"] = json!(old);
        let returned = fixture.run_selected(true, selection, false).unwrap();
        assert_eq!(returned["pulls"][0]["head"], new);
        assert_eq!(refusals(&returned, 1), ["head-moved"]);
        assert!(!successor.exists());
        assert_eq!(run_record(&path), ended);
        assert!(applied(&fixture).is_empty());
    }
}

/// A stale read of an already refused head leaves the newer run eligible for the next tick.
#[test]
fn a_stale_read_of_a_refused_head_cannot_supersede_its_replacement() {
    let mut fixture = Fixture::new();
    let old = fit(&mut fixture, 1);
    let refused = hand_over(&fixture, 1, &old, true);
    fixture.forge.details.get_mut(&1).unwrap()["draft"] = json!(true);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let refusal = run_record(&refused);
    assert_eq!(refusal["reason"], "draft");

    let stale = fixture.forge.details[&1].clone();
    fixture.forge.pulls.clear();
    let new = fit(&mut fixture, 1);
    let successor = receipt(&fixture, "run-new", 1, &new, true, "2026-12-26T13:00:00Z");
    batch_vote(&fixture, "run-new", &new);
    fixture.forge.detail_once.insert(1, stale);
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(tick["pulls"][0]["head"], new);
    assert_eq!(applied(&fixture), [1]);
    assert!(!successor.exists());

    fixture.forge.queue.push(1);
    let confirmed = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(confirmed["pulls"][0]["in_queue"], true);
    assert_eq!(applied(&fixture), [1]);
    assert_eq!(run_record(&successor)["state"], "queued");
    assert_eq!(run_record(&refused), refusal);
}

/// Unset selection preserves ordinary queueing and invalid selection sends nothing.
#[test]
fn act_without_a_selector_queues_all_eligible_heads() {
    for (selection, expected) in [
        (Selection::parse(None).unwrap(), vec![1, 2]),
        (Selection::Invalid, vec![]),
    ] {
        let mut fixture = Fixture::new();
        fit(&mut fixture, 1);
        fit(&mut fixture, 2);
        let tick = fixture.run_selected(true, selection, false).unwrap();
        assert_eq!(applied(&fixture), expected);
        if selection == Selection::Invalid {
            assert_eq!(tick["unreadable"], json!([INVALID_SELECTION]));
        }
    }
}

/// An unreadable source fences all selected batches and every PR it could name.
#[test]
fn unreadable_handover_fences_queue_sends_for_the_tick() {
    for (selection, unknown_pr, expected) in [
        (Selection::parse(None).unwrap(), false, vec![]),
        (Selection::Batches, false, vec![]),
        (Selection::Pull(1), false, vec![]),
        (Selection::Pull(2), false, vec![2]),
        (Selection::Pull(2), true, vec![]),
    ] {
        let mut fixture = Fixture::new();
        let head = fit(&mut fixture, 1);
        let other = fit(&mut fixture, 2);
        let path = hand_over(&fixture, 1, &head, true);
        receipt(
            &fixture,
            "run-other",
            2,
            &other,
            true,
            "2026-12-26T12:00:00Z",
        );
        let broken = if unknown_pr {
            path.with_file_name("landing.json")
        } else {
            path
        };
        fs::write(broken, "{").unwrap();
        let tick = fixture.run_selected(true, selection, false).unwrap();
        assert!(!tick["unreadable"].as_array().unwrap().is_empty(), "{tick}");
        assert_eq!(applied(&fixture), expected, "{tick}");
    }
}

/// Read only actual enqueue requests from the recorded admissions.
fn applied(fixture: &Fixture) -> Vec<u64> {
    fixture
        .calls
        .iter()
        .zip(fixture.asked())
        .filter_map(|(args, number)| args.iter().any(|arg| arg == "--apply").then_some(number))
        .collect()
}

#[test]
fn a_merged_head_is_never_sent_after_a_restart() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.queue.push(7);
    fixture.forge.runs.insert(7, MergeRun::placed(1));
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path)["state"], "queued");
    fixture.forge.queue.clear();
    let detail = fixture.forge.details.get_mut(&7).unwrap();
    detail["merged"] = json!(true);
    detail["state"] = json!("closed");
    detail["merge_commit_sha"] = json!("3".repeat(40));
    detail["merged_at"] = json!("2026-12-26T12:30:00Z");
    fixture.forge.runs.get_mut(&7).unwrap().status = "completed";
    fixture.forge.merged_runs.insert("3".repeat(40), 13);
    fixture.now += 30;
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let merged = run_record(&path);
    assert_eq!(merged["state"], "merged");
    assert_eq!(merged["number"], 7);
    assert_eq!(merged["reviewed_head"], head);
    assert_eq!(merged["merge_commit"], "3".repeat(40));
    assert_eq!(merged["merge_run_id"], "run-13");
    assert_eq!(merged["merge_time"], "2026-12-26T12:30:00Z");
    assert_eq!(merged["items"][0]["key"], ITEM);
    fixture.forge.details.remove(&7);
    fixture.now += 30;
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path), merged);
    assert!(fixture.calls.is_empty());
}

#[test]
fn duplicate_handovers_can_report_a_saved_merge_when_the_pull_read_fails() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    let detail = fixture.forge.details.get_mut(&7).unwrap();
    detail["merged"] = json!(true);
    detail["state"] = json!("closed");
    detail["merge_commit_sha"] = json!("3".repeat(40));
    detail["merged_at"] = json!("2026-12-26T12:30:00Z");
    fixture.forge.merged_runs.insert("3".repeat(40), 13);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let merged = run_record(&path);
    assert_eq!(merged["state"], "merged");
    receipt(
        &fixture,
        "run-followup",
        7,
        &head,
        true,
        "2026-12-26T12:01:00Z",
    );
    fixture.forge.details.remove(&7);
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(tick["unreadable"], json!([]));
    assert_eq!(tick["pulls"][0]["merge_commit"], merged["merge_commit"]);
    assert!(fixture.calls.is_empty());
}

fn dropped(fixture: &mut Fixture, group: &str, parent: &str) {
    let created = DateTime::<Utc>::from_timestamp(fixture.now, 0).unwrap();
    fixture.forge.dropped_runs.push(json!({
        "event":"merge_group","path":super::super::pace::WORKFLOW,
        "head_branch":"gh-readonly-queue/main/pr-7-base","head_sha":group,
        "id":7,"created_at":created,"status":"completed","conclusion":"failure"
    }));
    fixture
        .forge
        .group_parents
        .insert(group.into(), parent.into());
}

#[test]
fn a_dropped_replacement_can_refuse_the_head_after_an_older_group_was_observed() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.queue.push(7);
    fixture.forge.runs.insert(7, MergeRun::placed(1));
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path)["state"], "queued");
    fixture.forge.queue.clear();
    fixture.now += 30;
    dropped(&mut fixture, &"9".repeat(40), &head);
    fixture.now += 1;
    dropped(&mut fixture, &format!("{:040}", 7), &head);
    let observed = fixture.forge.dropped_runs.last_mut().unwrap();
    observed["status"] = json!("in_progress");
    observed["conclusion"] = Value::Null;
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["merge-run-red"]);
    assert_eq!(run_record(&path)["state"], "refused");
}

#[test]
fn a_dropped_group_of_a_descendant_cannot_refuse_the_restored_head() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    dropped(&mut fixture, &"9".repeat(40), &"a".repeat(40));
    fixture.forge.runs.insert(7, MergeRun::placed(0));
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["queued-before"]);
    assert!(!path.exists());
}

#[test]
fn a_required_status_on_the_dropped_group_is_final_without_a_failed_workflow() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.queue.push(7);
    fixture.forge.runs.insert(7, MergeRun::placed(1));
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path)["state"], "queued");
    fixture.forge.queue.clear();
    fixture
        .forge
        .statuses
        .insert(format!("{:040}", 7), "failure".into());
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["merge-run-red"]);
    assert_eq!(tick["pulls"][0]["ci_failure"]["id"], 61);
    assert_eq!(run_record(&path)["state"], "refused");
}

#[test]
fn an_unreadable_replacement_cannot_hide_the_observed_groups_failure() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.queue.push(7);
    fixture.forge.runs.insert(7, MergeRun::placed(1));
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path)["state"], "queued");
    fixture.forge.queue.clear();
    fixture
        .forge
        .statuses
        .insert(format!("{:040}", 7), "failure".into());
    fixture.forge.broken = Some("merge-runs");
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["merge-run-red"]);
    assert_eq!(tick["pulls"][0]["ci_failure"]["id"], 61);
    assert_eq!(run_record(&path)["state"], "refused");
}

#[test]
fn a_replacement_failure_and_unreadable_group_reads_are_reconciled() {
    for (broken, has_replacement, expected) in [
        ("merge-run-for-head", true, "merge-run-red"),
        ("merge-run-for-head", false, "unreadable"),
        ("replacement-parent", true, "unreadable"),
    ] {
        let mut fixture = Fixture::new();
        let head = fit(&mut fixture, 7);
        let path = hand_over(&fixture, 7, &head, true);
        fixture.forge.queue.push(7);
        fixture.forge.runs.insert(7, MergeRun::placed(1));
        fixture
            .run_selected(true, Selection::Batches, false)
            .unwrap();
        fixture.forge.queue.clear();
        fixture.now += 30;
        if has_replacement {
            dropped(&mut fixture, &"9".repeat(40), &head);
        }
        fixture.forge.broken = Some(broken);
        let tick = fixture
            .run_selected(true, Selection::Batches, false)
            .unwrap();
        assert_eq!(
            refusals(&tick, 7),
            [expected],
            "{broken}, {has_replacement}"
        );
        if expected == "unreadable" {
            assert_eq!(tick["pulls"][0]["detail"], "GitHub is away");
            assert_eq!(run_record(&path)["state"], "queued");
        } else {
            assert_eq!(tick["pulls"][0]["merge_run"], 7);
            assert_eq!(run_record(&path)["state"], "refused");
        }
    }
}

/// Confirm a missed red group applies only to its verified pull request head.
#[test]
fn a_dropped_group_that_was_never_observed_can_refuse_its_exact_head() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let group = format!("{:040}", 7);
    let created = DateTime::<Utc>::from_timestamp(fixture.now, 0).unwrap();
    fixture.forge.dropped_runs.push(
        json!({"event":"merge_group","path":super::super::pace::WORKFLOW,
        "head_branch":"gh-readonly-queue/main/pr-7-base", "head_sha":group,
        "id":7,"created_at":created,"status":"completed","conclusion":"failure"}),
    );
    fixture.forge.runs.insert(7, MergeRun::placed(0));
    fixture
        .forge
        .group_parents
        .insert(group.clone(), "f".repeat(40));
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["queued-before"]);
    fixture.forge.group_parents.insert(group, head.clone());
    fixture.now += 1;
    dropped(&mut fixture, &"a".repeat(40), &head);
    fixture.forge.dropped_runs.last_mut().unwrap()["conclusion"] = json!("cancelled");
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["merge-run-red"]);
    assert_eq!(run_record(&path)["state"], "refused");
}

#[test]
fn a_queue_entry_for_another_pr_head_is_unreadable_for_this_handover() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.queue.push(7);
    fixture.forge.queue_heads.insert(7, "f".repeat(40));
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["unreadable"]);
    assert_eq!(tick["unreadable"], json!(["handover-pr-7"]));
    assert!(!path.exists());
    assert!(fixture.calls.is_empty());
}

#[test]
fn an_observed_head_without_a_merge_group_cannot_be_sent_again() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let saved = hand_over(&fixture, 7, &head, true);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    fixture.forge.queue.push(7);
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&saved)["state"], "queued");
    fs::remove_file(fixture.state("queued.json")).unwrap();
    fixture.forge.queue.clear();
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["queued-before"]);
    assert_eq!(fixture.calls.len(), 1);
}

#[test]
fn an_incomplete_base_read_keeps_the_handed_over_claim() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.details.get_mut(&7).unwrap()["base"]["ref"] = Value::Null;
    let tick = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&tick, 7), ["unreadable"]);
    assert!(!path.exists());
}

#[test]
fn an_ordinary_send_keeps_its_refusal_time_across_a_keeper_outage() {
    for selection in [Selection::None, Selection::Pull(7)] {
        let mut fixture = Fixture::new();
        fit(&mut fixture, 7);
        let tick = |fixture: &mut Fixture| fixture.run_selected(true, selection, false).unwrap();
        tick(&mut fixture);
        fixture.now += 30;
        let first = tick(&mut fixture);
        assert_eq!(refusals(&first, 7), ["queued-before"]);
        fixture.keeper_away = true;
        fixture.now += 30;
        let interrupted = tick(&mut fixture);
        match selection {
            Selection::Pull(_) => {
                assert_eq!(refusals(&interrupted, 7), ["unreadable"]);
                assert!(interrupted["pulls"][0]["head"].is_null());
            }
            _ => assert_eq!(interrupted["pulls"], json!([])),
        }
        fixture.keeper_away = false;
        fixture.now += 30;
        let recovered = tick(&mut fixture);
        assert_eq!(
            recovered["pulls"][0]["refusal_since"]["queued-before"],
            first["pulls"][0]["refusal_since"]["queued-before"],
        );
        assert_eq!(fixture.calls.len(), 1);
    }
}

#[test]
fn a_red_merge_run_is_not_sent_again_and_the_refusal_keeps_its_time() {
    let mut fixture = Fixture::new();
    let head = fit(&mut fixture, 7);
    let path = hand_over(&fixture, 7, &head, true);
    fixture.forge.queue.push(7);
    fixture.forge.runs.insert(7, MergeRun::placed(1));
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    fixture.forge.queue.clear();
    fixture.forge.runs.get_mut(&7).unwrap().status = "completed";
    let first = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&first, 7), ["merge-run-red"]);
    assert_eq!(first["pulls"][0]["merge_run"], 7);
    assert!(first["pulls"][0]["failed_tests"]
        .as_array()
        .is_some_and(|tests| !tests.is_empty()));
    assert_eq!(run_record(&path)["state"], "refused");
    fixture.now += 30;
    fixture.forge.broken = Some("merge-runs");
    let failed = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(refusals(&failed, 7), ["unreadable"]);
    fixture.now += 30;
    fixture.forge.broken = None;
    let next = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(
        next["pulls"][0]["refusal_since"]["merge-run-red"],
        first["at"]
    );
    assert!(fixture.calls.is_empty());
}
