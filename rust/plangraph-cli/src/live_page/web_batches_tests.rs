use super::*;
use crate::throughput::batches::{Milestone, Status};
use std::{cell::RefCell, fs, path::Path};

const AT: i64 = 1_798_279_200;
const REPO: &str = "example/sample";
const PICK: &str = "plangraph:ONE-PIPELINE-H1-FIXTURE";
const REVIEW: &str = "plangraph:ONE-PIPELINE-B3-FIXTURE";
const WRITE: &str = "plangraph:ONE-PIPELINE-B4-FIXTURE";

/// Name visible incident owners and the fixture's batch item.
fn plan() -> Value {
    json!({"items":[
        {"project":"sample","key":"sample:BUILD"},
        {"project":"plangraph","key":PICK},
        {"project":"plangraph","key":REVIEW},
        {"project":"plangraph","key":WRITE},
        {"project":"plangraph","key":format!("{WRITE}-REGRESSION-1")},
        {"project":"plangraph","key":"plangraph:FIXTURE-WATCH-INCIDENT"}
    ]})
}

/// Represent a batch with independently selectable faults.
fn broken(failures: &[Stage]) -> Batch {
    Batch {
        id: "pick-fixture".into(),
        repository: REPO.into(),
        computer: "fixture-writer".into(),
        items: vec!["sample:BUILD".into()],
        updated_at: AT,
        steps: [
            Stage::Pick,
            Stage::Admission,
            Stage::Write,
            Stage::Review,
            Stage::Land,
            Stage::Install,
            Stage::Close,
            Stage::Shown,
        ]
        .map(|step| Milestone {
            step,
            at: Some(AT),
            state: if failures.contains(&step) {
                Status::Broken
            } else {
                Status::Done
            },
            reason: None,
            link: None,
            incident: None,
            proofs: vec![],
        }),
    }
}

/// Load a private-word policy from the fixture directory.
fn fixture_words(root: &Path, list: &str) -> PrivateWords {
    let path = root.join("scrub");
    fs::write(&path, list).unwrap();
    PrivateWords::read(&path).unwrap()
}

/// Use the publisher's persisted alert deduplication while replacing only incident delivery.
fn alarms(path: &Path, batch: Batch, delivered: &RefCell<Vec<(String, String)>>) {
    let mut alerts = super::super::web_alerts::Alerts::load(path.to_owned(), &|_| false);
    let words = fixture_words(path.parent().unwrap(), "");
    report(&[batch], &plan(), &words, |id, item, message| {
        alerts.once(id, "delivered", || {
            delivered.borrow_mut().push((item.into(), message.into()));
            true
        });
    });
}

#[test]
fn the_first_broken_step_raises_one_alarm() {
    let root = tempfile::tempdir().unwrap();
    let sent = RefCell::new(vec![]);
    alarms(
        &root.path().join("web-alerts.json"),
        broken(&[Stage::Write, Stage::Review, Stage::Close]),
        &sent,
    );
    assert_eq!(
        *sent.borrow(),
        vec![(
            WRITE.into(),
            "pipeline-plan: batch pick-fixture broke at write and check.".into()
        )]
    );
}

#[test]
fn a_repeated_look_raises_none_even_when_the_first_fault_moves() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("web-alerts.json");
    let sent = RefCell::new(vec![]);
    alarms(&path, broken(&[Stage::Write]), &sent);
    alarms(&path, broken(&[Stage::Write]), &sent);
    alarms(&path, broken(&[Stage::Review]), &sent);
    assert_eq!(sent.borrow().len(), 1);
}

/// B6 evidence remains on the public row without a second alarm from the publisher.
#[test]
fn b6_incidents_are_shown_without_creating_an_h8_alarm() {
    let mut row = broken(&[Stage::Install, Stage::Close]);
    row.steps[5].incident = Some("plangraph:FIXTURE-WATCH-INCIDENT".into());
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "fixture-secret\n");
    report(std::slice::from_ref(&row), &plan(), &words, |_, _, _| {
        panic!("B6 owns this incident")
    });
    let bytes = data(
        vec![row],
        &plan(),
        &Value::Null,
        &json!({"hosts":[{"host":"fixture-writer"}]}),
        Some(&words),
        AT,
        None,
    );
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        output["batches"][0]["steps"][5]["incident"],
        "#sel=plangraph:FIXTURE-WATCH-INCIDENT"
    );
}

/// Published evidence retains public links and withholds private targets.
#[test]
fn the_page_uses_the_published_roster_and_withholds_hidden_items_and_unsafe_proof() {
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "fixture-secret\nre:/pull/42$\n");
    let mut row = broken(&[Stage::Review]);
    row.steps[3].reason = Some("Wait for fixture-secret".into());
    row.steps[3].link = Some("https://github.com/example/other/pull/42".into());
    let commit = format!("https://github.com/{REPO}/commit/{}", "a1".repeat(20));
    row.steps[4].link = Some(commit.clone());
    row.steps[5].link = Some(format!("https://github.com/{REPO}/pull/42"));
    let mut hidden = broken(&[]);
    hidden.id = "pick-hidden".into();
    hidden.items = vec!["hidden:JOB".into()];
    let mut plan = plan();
    plan["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"project":"hidden","key":"hidden:JOB"}));
    let groups = json!({"projects":[{"project":"hidden","hidden":true}]});
    let bytes = data(
        vec![row, hidden],
        &plan,
        &groups,
        &Value::Null,
        Some(&words),
        AT,
        None,
    );
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    let rows = output["batches"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["computer"], "");
    assert_eq!(rows[0]["steps"][3]["link"], "./batches.json");
    assert_eq!(rows[0]["steps"][3]["reason"], "Wait for [redacted]");
    assert_eq!(rows[0]["steps"][4]["link"], commit);
    assert_eq!(rows[0]["steps"][5]["link"], "./batches.json");
}

#[test]
fn a_pipeline_alarm_can_open_a_regression_on_a_done_owner() {
    let item = json!({"state":"done"});
    let allowed = super::super::deliver_to_item(&item, "batch broke", true, || Ok(()));
    assert!(allowed.is_ok());
    let refused = super::super::deliver_to_item(&item, "page broke", false, || {
        panic!("the release warning cannot reopen a closed item")
    });
    assert!(refused.is_err());
}

/// Seed the local writer receipt read by the publisher.
fn pick_receipt(root: &Path, batch_id: &str, state: &str) {
    use pg_worker_core::run::chain_record::{write, ChainRecord, Step};

    let run = root.join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-fixture","host":"fixture-writer"
        })
        .to_string(),
    )
    .unwrap();
    let record = ChainRecord::decode(Step::Pick, json!({
        "schema":1,"attempt":1,"batch_id":batch_id,"writer_run_id":"run-fixture",
        "repository":REPO,"items":[{"key":"sample:BUILD","revision":1}],
        "time":"2026-12-26T10:00:00Z","state":state,"reason":"Its prerequisites passed.",
        "wish":"sample:BUILD","card_digest":"card","brief_digest":"brief",
        "created":"2026-12-26T10:00:00Z","expires":"2026-12-26T10:00:00Z","start_given_by":"owner"
    })).unwrap();
    write(&run, Step::Pick, &record).unwrap();
}

/// Use the fixture's state and scrub list without reading the host configuration.
fn publisher_env(root: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "PLANGRAPH_SPAWN_STATE".into(),
            root.to_string_lossy().into_owned(),
        ),
        (
            "PLANGRAPH_SCRUB_WORDS".into(),
            root.join("scrub").to_string_lossy().into_owned(),
        ),
        ("PLANGRAPH_HOST".into(), "fixture-writer".into()),
    ])
}

/// The public row reflects the stored writer receipt and the release timestamp.
#[test]
fn the_live_data_publisher_reads_the_writers_chain_and_reuses_the_release_time() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("scrub"), "").unwrap();
    pick_receipt(root.path(), "pick-fixture", "done");
    let env = publisher_env(root.path());
    let mut files = Files::from([
        ("plan.json".into(), plan().to_string().into_bytes()),
        (
            "agents.json".into(),
            br#"{"hosts":[{"host":"fixture-writer"}]}"#.to_vec(),
        ),
    ]);
    publish(&mut files, &env, REPO, AT, |_, _, _| {
        panic!("there are no broken stages")
    });
    let output: Value = serde_json::from_slice(&files[FILE]).unwrap();
    let steps = &output["batches"][0]["steps"];
    assert_eq!(output["generated_at"], AT);
    assert_eq!(output["batches"][0]["computer"], "fixture-writer");
    assert_eq!(steps[0]["link"], "#sel=sample:BUILD");
    assert_eq!(steps[1]["state"], "missing");
    assert_eq!(steps[7]["at"], AT);
}

/// Deliver to a fixture Keeper and feed its next snapshot back through publication.
#[test]
fn private_batch_ids_are_masked_before_incident_delivery_and_publication() {
    let root = tempfile::tempdir().unwrap();
    let private = "fixture-secret";
    fs::write(root.path().join("scrub"), private).unwrap();
    pick_receipt(root.path(), "pick-fixture-secret", "broken");
    let env = publisher_env(root.path());
    let mut snapshot = plan();
    let mut files = Files::new();
    let ledger = root.path().join("web-alerts.json");
    for _ in 0..2 {
        files.insert("plan.json".into(), snapshot.to_string().into_bytes());
        let mut alerts = super::super::web_alerts::Alerts::load(ledger.clone(), &|_| false);
        publish(&mut files, &env, REPO, AT, |id, item, message| {
            assert!(
                !message.contains(private),
                "private batch ID sent to Keeper"
            );
            assert!(!id.contains(private), "private batch ID in the alert key");
            alerts.once(id, "delivered", || {
                assert_eq!(item, PICK);
                let owner = snapshot["items"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|row| row["key"] == item)
                    .unwrap();
                assert!(owner["incidents"].is_null(), "duplicate Keeper incident");
                owner["incidents"] = json!([{"text":message}]);
                owner["description"] = json!(message);
                true
            });
        });
    }
    let batches: Value = serde_json::from_slice(&files[FILE]).unwrap();
    let shown = batches["batches"][0]["id"].as_str().unwrap();
    let published_plan: Value = serde_json::from_slice(&files["plan.json"]).unwrap();
    let incident = published_plan["items"][1]["incidents"][0]["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        incident,
        format!("pipeline-plan: batch {shown} broke at pick.")
    );
    assert!(!incident.contains(private));
    assert!(!std::str::from_utf8(&files[FILE]).unwrap().contains(private));
    assert!(!std::str::from_utf8(&files["plan.json"])
        .unwrap()
        .contains(private));

    snapshot["items"][1]["key"] = json!(format!("{PICK}-{private}"));
    files.insert("plan.json".into(), snapshot.to_string().into_bytes());
    publish(&mut files, &env, REPO, AT, |_, _, _| {
        panic!("the incident owner key is private")
    });

    fs::remove_file(root.path().join("scrub")).unwrap();
    files.insert("plan.json".into(), plan().to_string().into_bytes());
    publish(&mut files, &env, REPO, AT, |_, _, _| {
        panic!("the publisher has no private-word policy")
    });
}

#[test]
fn masked_opaque_ids_keep_the_batch_row_without_releasing_the_id() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("scrub");
    fs::write(&path, "").unwrap();
    let words = PrivateWords::read(&path).unwrap();
    let mut row = broken(&[]);
    row.id = format!("run-{}", "a1".repeat(16));
    let raw = row.id.clone();
    let bytes = data(
        vec![row],
        &plan(),
        &Value::Null,
        &Value::Null,
        Some(&words),
        AT,
        None,
    );
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    let shown = output["batches"][0]["id"].as_str().unwrap();
    assert!(shown.starts_with("batch-"));
    assert_ne!(shown, raw);
    assert!(!String::from_utf8(bytes).unwrap().contains(&raw));
}

/// An ambiguous plan match withholds the alarm.
#[test]
fn an_ambiguous_stage_owner_does_not_receive_an_incident() {
    let mut plan = plan();
    plan["items"].as_array_mut().unwrap().push(json!({
        "project":"plangraph","key":"plangraph:ONE-PIPELINE-B4-SECOND-FIXTURE"
    }));
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "");
    report(&[broken(&[Stage::Write])], &plan, &words, |_, _, _| {
        panic!("an ambiguous stage owner cannot receive an incident")
    });
}

#[test]
fn private_filesystem_diagnostics_are_held_back() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("scrub");
    fs::write(&path, "").unwrap();
    let words = PrivateWords::read(&path).unwrap();
    for diagnostic in [
        "Unable to open /private/fixture",
        "Unable to open ~/private/fixture",
        "Unable to open file:///private/fixture",
        "Two\nlines",
        &"x".repeat(1025),
    ] {
        assert_eq!(public_text(&words, diagnostic), None);
    }
}
