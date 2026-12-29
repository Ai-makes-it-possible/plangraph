use super::*;
use crate::throughput::batches::{Milestone, Status};
use std::{fs, path::Path};

#[path = "web_batches_tests/regressions.rs"]
mod regressions;

const AT: i64 = 1_798_279_200;
const REPO: &str = "example/sample";

/// Name the fixture batch item and its recorded watch incident.
fn plan() -> Value {
    json!({"items":[
        {"project":"sample","key":"sample:BUILD"},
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
        steps: Stage::ALL.map(|step| Milestone {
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

/// Published evidence retains public links and withholds private targets.
#[test]
fn the_page_masks_private_computers_and_withholds_hidden_items_and_unsafe_proof() {
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "fixture-secret\nre:/pull/42$\n");
    let mut row = broken(&[Stage::Review]);
    row.computer = "fixture-secret".into();
    row.steps[3].reason = Some("Wait for fixture-secret".into());
    row.steps[3].link = Some("https://github.com/example/other/pull/42".into());
    let commit = format!("https://github.com/{REPO}/commit/{}", "a1".repeat(20));
    row.steps[4].link = Some(commit.clone());
    row.steps[5].link = Some(format!("https://github.com/{REPO}/pull/42"));
    row.steps[5].incident = Some("plangraph:FIXTURE-WATCH-INCIDENT".into());
    let mut hidden = broken(&[]);
    hidden.id = "pick-hidden".into();
    hidden.items = vec!["hidden:JOB".into()];
    let mut plan = plan();
    plan["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"project":"hidden","key":"hidden:JOB"}));
    let groups = json!({"projects":[{"project":"hidden","hidden":true}]});
    let bytes = data(vec![row, hidden], &plan, &groups, &words, AT, None);
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    let rows = output["batches"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["computer"], "");
    assert_eq!(rows[0]["steps"][3]["link"], "./batches.json");
    assert_eq!(rows[0]["steps"][3]["reason"], "Wait for [redacted]");
    assert_eq!(rows[0]["steps"][4]["link"], commit);
    assert_eq!(rows[0]["steps"][5]["link"], "./batches.json");
    assert_eq!(
        rows[0]["steps"][5]["incident"],
        "#sel=plangraph:FIXTURE-WATCH-INCIDENT"
    );
}

/// Seed the local writer receipt read by the publisher.
fn pick_receipt(root: &Path) {
    use pg_worker_core::run::chain_record::{write, Pick, Receipt};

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
    let record = serde_json::from_value::<Receipt<Pick>>(json!({
        "schema":1,"attempt":1,"batch_id":"pick-fixture","writer_run_id":"run-fixture",
        "repository":REPO,"items":[{"key":"sample:BUILD","revision":"r1"}],
        "time":"2026-12-26T10:00:00Z","state":"picked","reason":"Its prerequisites passed.",
        "wish":"sample:BUILD","card_digest":"card","brief_digest":"brief",
        "created":"2026-12-26T10:00:00Z","expires":"2026-12-26T10:00:00Z","start_given_by":"owner"
    }))
    .unwrap();
    write(root, &record).unwrap();
}

/// Use the fixture's state and scrub list without reading the host configuration.
fn publisher_env(root: &Path) -> BTreeMap<String, String> {
    [
        ("PLANGRAPH_SPAWN_STATE", root.to_string_lossy().into_owned()),
        ("PLANGRAPH_HOST", "fixture-writer".into()),
    ]
    .map(|(key, value)| (key.into(), value))
    .into()
}

/// The public row reflects the stored writer receipt and the release timestamp.
#[test]
fn the_live_data_publisher_reads_the_writers_chain_and_reuses_the_release_time() {
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "");
    pick_receipt(root.path());
    let env = publisher_env(root.path());
    let mut files = Files::from([("plan.json".into(), plan().to_string().into_bytes())]);
    publish(&mut files, &env, REPO, AT, &words);
    let output: Value = serde_json::from_slice(&files[FILE]).unwrap();
    assert!(valid(&output));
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
    let words = fixture_words(root.path(), "");
    let mut row = broken(&[]);
    row.id = format!("run-{}", "a1".repeat(16));
    let raw = row.id.clone();
    let bytes = data(vec![row], &plan(), &Value::Null, &words, AT, None);
    let output: Value = serde_json::from_slice(&bytes).unwrap();
    let shown = output["batches"][0]["id"].as_str().unwrap();
    assert!(shown.starts_with("batch-"));
    assert_ne!(shown, raw);
    assert!(!String::from_utf8(bytes).unwrap().contains(&raw));
}

#[test]
fn private_filesystem_diagnostics_are_held_back() {
    let root = tempfile::tempdir().unwrap();
    let words = fixture_words(root.path(), "");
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
