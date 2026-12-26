use super::*;
use crate::throughput::batches::{Milestone, Status};
use std::{cell::RefCell, fs, path::Path};

const AT: i64 = 1_798_279_200;
const REPO: &str = "example/sample";
const REVIEW: &str = "plangraph:ONE-PIPELINE-B3-FIXTURE";
const WRITE: &str = "plangraph:ONE-PIPELINE-B4-FIXTURE";

/// Name visible incident owners and the fixture's batch item.
fn plan() -> Value {
    json!({"items":[
        {"project":"sample","key":"sample:BUILD"},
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

/// Use the publisher's persisted alert deduplication while replacing only incident delivery.
fn alarms(path: &Path, batch: Batch, delivered: &RefCell<Vec<(String, String)>>) {
    let mut alerts = super::super::web_alerts::Alerts::load(path.to_owned(), &|_| false);
    report(&[batch], &plan(), |id, item, message| {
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

#[test]
fn b6_incidents_are_shown_without_creating_an_h8_alarm() {
    let mut row = broken(&[Stage::Install, Stage::Close]);
    row.steps[5].incident = Some("plangraph:FIXTURE-WATCH-INCIDENT".into());
    report(std::slice::from_ref(&row), &plan(), |_, _, _| {
        panic!("B6 owns this incident")
    });
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("scrub");
    fs::write(&path, "fixture-secret\n").unwrap();
    let words = PrivateWords::read(&path).unwrap();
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

#[test]
fn the_page_uses_the_published_roster_and_withholds_hidden_items_and_unsafe_proof() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("scrub");
    fs::write(&path, "fixture-secret\n").unwrap();
    let words = PrivateWords::read(&path).unwrap();
    let mut row = broken(&[Stage::Review]);
    row.steps[3].reason = Some("Wait for fixture-secret".into());
    row.steps[3].link = Some("https://github.com/example/other/pull/42".into());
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

#[test]
fn the_live_data_publisher_reads_the_writers_chain_and_reuses_the_release_time() {
    use pg_worker_core::run::chain_record::{write, ChainRecord, Step};

    let root = tempfile::tempdir().unwrap();
    let scrub = root.path().join("scrub");
    fs::write(&scrub, "").unwrap();
    let run = root.path().join("runs/run-fixture");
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
        "schema":1,"attempt":1,"batch_id":"pick-fixture","writer_run_id":"run-fixture",
        "repository":REPO,"items":[{"key":"sample:BUILD","revision":1}],
        "time":"2026-12-26T10:00:00Z","state":"done","reason":"Its prerequisites passed.",
        "wish":"sample:BUILD","card_digest":"card","brief_digest":"brief",
        "created":"2026-12-26T10:00:00Z","expires":"2026-12-26T10:00:00Z","start_given_by":"owner"
    })).unwrap();
    write(&run, Step::Pick, &record).unwrap();
    let env = BTreeMap::from([
        (
            "PLANGRAPH_SPAWN_STATE".into(),
            root.path().to_string_lossy().into_owned(),
        ),
        (
            "PLANGRAPH_SCRUB_WORDS".into(),
            scrub.to_string_lossy().into_owned(),
        ),
        ("PLANGRAPH_HOST".into(), "fixture-writer".into()),
    ]);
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

#[test]
fn an_ambiguous_stage_owner_does_not_receive_an_incident() {
    let mut plan = plan();
    plan["items"].as_array_mut().unwrap().push(json!({
        "project":"plangraph","key":"plangraph:ONE-PIPELINE-B4-SECOND-FIXTURE"
    }));
    report(&[broken(&[Stage::Write])], &plan, |_, _, _| {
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
