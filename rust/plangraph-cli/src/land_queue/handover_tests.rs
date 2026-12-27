use super::*;
use crate::land_queue::tests::fixture::{forge::MergeRun, refusals, Fixture, ITEM, SLUG};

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
    let state = fixture.home().join(".local/state/plangraph");
    let run = "run-batch";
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
        "items":[item],"time":"2026-12-26T12:00:00Z","attempt":1,"state":"handed over",
        "number":number,"reviewed_head":head,"ci":{"run":17,"attempt":2},
        "since":"2026-12-26T12:00:00Z"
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

fn run_record(path: &std::path::Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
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

    let mut unpicked = Fixture::new();
    let head = fit(&mut unpicked, 1);
    let out = hand_over(&unpicked, 1, &head, false);
    unpicked
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert!(unpicked
        .calls
        .iter()
        .all(|args| !args.iter().any(|arg| arg == "--apply")));
    assert!(!out.exists());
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
    fixture.forge.pulls.clear();
    fixture.now += 30;
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    let merged = run_record(&path);
    assert_eq!(merged["state"], "merged");
    assert_eq!(merged["number"], 7);
    assert_eq!(merged["reviewed_head"], head);
    assert_eq!(merged["merge_commit"], "3".repeat(40));
    assert_eq!(merged["merge_run_id"], "run-7");
    assert_eq!(merged["merge_time"], "2026-12-26T12:30:00Z");
    assert_eq!(merged["items"][0]["key"], ITEM);
    fixture.now += 30;
    fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(run_record(&path), merged);
    assert!(fixture.calls.is_empty());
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
    let next = fixture
        .run_selected(true, Selection::Batches, false)
        .unwrap();
    assert_eq!(
        next["pulls"][0]["refusal_since"]["merge-run-red"],
        first["at"]
    );
    assert!(fixture.calls.is_empty());
}
