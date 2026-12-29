use super::{steps::Show, *};
use pg_worker_core::run::chain_record::{
    self, Admission, Install, LandingQueue, Outcome, Pick, Receipt, Step, Vote, Write,
};
use serde_json::{json, Value};

#[path = "batches_attempt_tests.rs"]
mod attempts;

const NOW: i64 = 1_798_279_200;
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REPO: &str = "example/sample";
const AT: &str = "2026-12-26T10:00:00Z";

/// Build a fixture in the producer's wire format.
fn wire(state: &str, fields: Value) -> Value {
    let mut shared = json!({
        "schema":1, "attempt":1, "batch_id":"pick-fixture",
        "writer_run_id":"run-fixture", "repository":REPO, "items":[{"key":"sample:BUILD","revision":"r1"}],
        "time":AT, "state":state,
    });
    shared
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    shared
}

/// Project a typed fixture with the same conversion as the on-disk reader.
fn observed<T: Show>(value: &Value) -> (Slot, Observation) {
    let row =
        Observation::from_receipt(serde_json::from_value::<Receipt<T>>(value.clone()).unwrap());
    (T::SLOT, row)
}

/// The typed writer's base receipt doubles as the transport test input.
fn admission() -> Value {
    wire(
        "admitted",
        json!({"claimant":"writer","epochs":{"sample:BUILD":1},"computer":"fixture-node","branch":"refs/heads/batch/fixture","base_commit":HEAD}),
    )
}

/// A write can be saved while the head is being recorded or fully checked.
fn written() -> Value {
    wire(
        "checked",
        json!({"head":HEAD,"basis":HEAD,"gates":[{"tests":"passed"}],"check_stamp":"stamp","saved_step":"tested"}),
    )
}

/// A checked review names its head.
fn vote() -> Value {
    wire(
        "accepted",
        json!({"head":HEAD,"basis":HEAD,"seats":[{"computer":"fixture-review","run_id":"run-review","served_family":"example","from":HEAD,"through":HEAD,"verdict":"accept","high":0,"med":0,"low":0,"guarded_paths":""}],"waiting":[]}),
    )
}

/// The latest activation carries the watch and goal evidence.
fn install() -> Value {
    wire(
        "installed",
        json!({"entries":[{"computer":"fixture-install","contains_merge_commit":true,"activation":"activation","revision":HEAD,"acceptance_digest":"digest","answers":{"goal":"passed"},"watch_start":AT,"watch_end":AT}]}),
    )
}

/// Use each producer's canonical file, including a controller-owned merge and close.
fn landing_queue() -> Value {
    wire(
        "merged",
        json!({"number":42,"reviewed_head":HEAD,"merge_run_id":"run-merge","merge_commit":HEAD,"merge_time":AT,"since":AT}),
    )
}

/// Return the proof that closes a batch.
fn outcome() -> Value {
    wire(
        "done",
        json!({"missing_goals":[],"proofs":{"goal":{"line":"Goal passed","reference":format!("https://github.com/{REPO}/pull/42")}}}),
    )
}

/// A complete set of observations from the currently supported producer states.
fn full() -> Vec<(Slot, Observation)> {
    vec![
        observed::<Pick>(&wire(
            "picked",
            json!({"items":[{"key":"sample:BUILD","revision":"before-claim"}],"wish":"sample:WISH","card_digest":"card","brief_digest":"brief","created":AT,"expires":AT,"start_given_by":"owner","reason":"picked for review"}),
        )),
        observed::<Admission>(&admission()),
        observed::<Write>(&written()),
        observed::<Vote>(&vote()),
        observed::<LandingQueue>(&landing_queue()),
        observed::<Install>(&install()),
        observed::<Outcome>(&outcome()),
    ]
}

/// Add a trusted writer record to a set of receipts without inventing missing steps.
fn run(records: Vec<(Slot, Observation)>) -> Run {
    Run {
        id: "run-fixture".into(),
        computer: "fixture-node".into(),
        batch: None,
        started: None,
        gaps: BTreeMap::new(),
        receipts: records,
    }
}

#[test]
fn a_full_batch_with_a_64_character_head_has_eight_steps_with_times() {
    let rows = project([run(full())], REPO, NOW);
    let steps = &rows[0].steps;
    assert_eq!(steps.len(), 8);
    assert!(steps
        .iter()
        .all(|step| step.state == Status::Done && step.at.is_some()));
    assert_eq!(
        steps[4].link.as_deref(),
        Some("https://github.com/example/sample/pull/42")
    );
    assert!(steps[2].proofs[0].line.contains("stamp"));
    assert!(steps[3].proofs[0].line.contains("accept"));
    assert!(steps[5].proofs[0]
        .line
        .contains("contains the merge commit"));
    assert!(steps[5].proofs[1].line.contains("goal passed"));
    assert_eq!(steps[6].proofs[0].line, "Goal passed");
    assert_eq!(steps[7].at, Some(NOW));
}

/// Replace the active claim with the release receipt written by the producer.
fn released_admission(reason: Option<&str>) -> Vec<(Slot, Observation)> {
    let mut records = full();
    let mut value = admission();
    value["attempt"] = json!(2);
    value["state"] = json!("released");
    value["reason"] = json!(reason);
    records[1] = observed::<Admission>(&value);
    records
}

/// A normally retired claim still proves the batch passed admission.
#[test]
fn admission_released_after_merge_is_done() {
    let reason = Some("landing merged");
    let rows = project([run(released_admission(reason))], REPO, NOW);
    let step = &rows[0].steps[1];
    assert_eq!(step.state, Status::Done);
    assert_eq!(step.reason.as_deref(), reason);
}

/// Other ways an admission was released remain visible as interruptions.
#[test]
fn admission_released_without_merge_is_broken() {
    for reason in [
        "landing refused",
        "landing handover ended",
        "successful writer has no landing receipt after 48 hours",
        "writer ended before landing handoff",
    ] {
        let rows = project([run(released_admission(Some(reason)))], REPO, NOW);
        let step = &rows[0].steps[1];
        assert_eq!(step.state, Status::Broken);
        assert_eq!(step.reason.as_deref(), Some(reason));
    }
    // The producer requires a reason on a released receipt before the page can read it.
    let path = tempfile::tempdir().unwrap();
    let mut value = admission();
    value["state"] = json!("released");
    let invalid = serde_json::from_value::<Receipt<Admission>>(value).unwrap();
    assert!(chain_record::write(path.path(), &invalid).is_err());
}

#[test]
fn a_missing_record_is_shown_as_missing_and_cannot_close_a_batch() {
    let mut records = full();
    records.retain(|(slot, _)| !matches!(slot, Slot::Stage(Stage::Pick | Stage::Close)));
    let rows = project([run(records)], REPO, NOW);
    for index in [0, 6] {
        assert_eq!(rows[0].steps[index].state, Status::Missing);
        assert_eq!(rows[0].steps[index].at, None);
        assert_eq!(rows[0].steps[index].reason.as_deref(), Some(NOT_WRITTEN));
    }
    assert_eq!(rows[0].steps[4].state, Status::Done);
    assert_eq!(rows[0].steps[5].state, Status::Done);
}

/// Successful state words cannot stand in for missing evidence on the page.
#[test]
fn a_successful_state_needs_its_corresponding_proof() {
    let mut records = full();
    let mut no_stamp = written();
    no_stamp["check_stamp"] = json!("");
    records[2] = observed::<Write>(&no_stamp);
    let mut no_votes = vote();
    no_votes["seats"] = json!([]);
    records[3] = observed::<Vote>(&no_votes);
    let mut no_activation = install();
    no_activation["entries"] = json!([]);
    records[5] = observed::<Install>(&no_activation);
    let mut missing_goal = outcome();
    missing_goal["missing_goals"] = json!(["goal"]);
    records[6] = observed::<Outcome>(&missing_goal);

    let rows = project([run(records)], REPO, NOW);
    for index in [2, 3, 5, 6] {
        let step = &rows[0].steps[index];
        assert_eq!(step.state, Status::Missing);
        assert_eq!(step.at, None);
        assert_eq!(step.link, None);
    }
}

#[test]
fn a_batch_counts_once_on_its_writer_computer() {
    let rows = project([run(full()), run(full())], REPO, NOW);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].computer, "fixture-node");
    assert!(project([run(full())], REPO, NOW + 2 * 86_400 + 1).is_empty());
}

#[test]
fn a_waiting_step_names_its_reason() {
    let mut records = full();
    let mut waiting = vote();
    waiting["state"] = json!("waiting");
    waiting["reason"] = json!("Waiting for a reviewing seat");
    waiting["waiting"] = json!([{"seat":"fixture-seat","reason":"No capacity","next_try":AT}]);
    records[3] = observed::<Vote>(&waiting);
    let rows = project([run(records)], REPO, NOW);
    assert_eq!(rows[0].steps[3].state, Status::Waiting);
    assert_eq!(
        rows[0].steps[3].reason.as_deref(),
        Some("Waiting for a reviewing seat")
    );
    assert!(rows[0].steps[3].proofs[1]
        .line
        .contains("No capacity. Next try 2026-12-26T10:00:00"));
}

/// Only the owner-imported writer file is visible alongside the local controller receipts.
#[test]
fn remote_files_require_the_authenticated_owner_and_the_controller_owns_outcome() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let state = root.path();
    let run = state.join("runs/run-fixture");
    fs::create_dir_all(&run).unwrap();
    let base = json!({"run_id":"run-fixture","host":"fixture-node"});
    fs::write(run.join("record.json"), base.to_string()).unwrap();
    chain_record::write(
        state,
        &serde_json::from_value::<Receipt<LandingQueue>>(landing_queue()).unwrap(),
    )
    .unwrap();
    chain_record::write(
        state,
        &serde_json::from_value::<Receipt<Outcome>>(outcome()).unwrap(),
    )
    .unwrap();
    let read_runs = || read(state, "fixture-controller", &Default::default(), NOW).runs;
    assert!(project(read_runs(), REPO, NOW).is_empty());

    let folder = state.join("run-lifecycle");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("owner-projection.json"),
        json!({
            "hosts":{"fixture-node":{"current_at":NOW,"runs":{"run-fixture":base}}},
            "retained_metadata":"x".repeat(9 * 1024 * 1024)
        })
        .to_string(),
    )
    .unwrap();
    let receipt = admission();
    let import = |owner| {
        chain_record::import(
            state,
            "run-fixture",
            owner,
            Admission::FILE,
            &receipt,
            false,
        )
        .unwrap()
    };
    import("fixture-node");
    let rows = project(read_runs(), REPO, NOW);
    assert_eq!(rows[0].steps[1].state, Status::Done);
    assert_eq!(rows[0].steps[2].state, Status::Missing);
    assert_eq!(rows[0].steps[4].state, Status::Done);
    assert_eq!(rows[0].steps[6].state, Status::Done);

    fs::remove_file(run.join("chain").join(Admission::FILE)).unwrap();
    import("fixture-other");
    let stage = &project(read_runs(), REPO, NOW)[0].steps[1];
    assert_eq!(stage.reason.as_deref(), Some(FOREIGN));
    let mut local = serde_json::from_value::<Receipt<Admission>>(receipt).unwrap();
    local.common.attempt = 2;
    chain_record::write(state, &local).unwrap();
    fs::remove_file(run.join("chain").join(Outcome::FILE)).unwrap();
    let rows = project(read_runs(), REPO, NOW);
    assert_eq!(rows[0].steps[1].state, Status::Missing);
    assert_eq!(rows[0].steps[6].state, Status::Missing);
    fs::write(run.join("chain").join(Admission::FILE), "{").unwrap();
    assert_eq!(
        project(read_runs(), REPO, NOW)[0].steps[1]
            .reason
            .as_deref(),
        Some(UNREADABLE)
    );
}

#[test]
fn a_contradictory_attempt_or_old_head_does_not_prove_review() {
    let mut differing = full();
    let mut contradictory = vote();
    contradictory["reason"] = json!("different contents at the same attempt");
    differing[3] = observed::<Vote>(&contradictory);
    let rows = project([run(full()), run(differing)], REPO, NOW);
    assert_eq!(rows[0].steps[3].state, Status::Missing);

    for head in ["", &"b".repeat(40)] {
        let mut records = full();
        let mut write = written();
        write["head"] = json!(head);
        write["attempt"] = json!(2);
        write["state"] = json!("saved");
        records.push(observed::<Write>(&write));
        let rows = project([run(records)], REPO, NOW);
        assert_eq!(rows[0].steps[2].state, Status::Running);
        assert!(rows[0].steps[3..7]
            .iter()
            .all(|step| step.state == Status::Missing));
    }
}

#[test]
fn batches_needing_attention_precede_newer_finished_batches() {
    let one_fault = |id: &str, state: &str| {
        let mut record = vote();
        let run_id = format!("run-{id}");
        record["state"] = json!(state);
        record["batch_id"] = json!(id);
        record["writer_run_id"] = json!(run_id);
        record["time"] = json!("2026-12-26T09:00:00Z");
        Run {
            id: run_id,
            computer: "fixture-node".into(),
            ..run(vec![observed::<Vote>(&record)])
        }
    };
    let rows = project(
        [
            run(full()),
            one_fault("waiting", "waiting"),
            one_fault("broken", "broken"),
        ],
        REPO,
        NOW,
    );
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["broken", "waiting", "pick-fixture"]
    );
}

#[test]
fn a_new_activation_supersedes_the_failed_watch_on_its_computer() {
    let mut records = full();
    let mut current = install();
    let mut failed = current["entries"][0].clone();
    failed["watch_start"] = json!("2026-12-26T09:59:00Z");
    failed["answers"]["goal"] = json!("failed");
    current["entries"].as_array_mut().unwrap().insert(0, failed);
    records[5] = observed::<Install>(&current);
    let rows = project([run(records)], REPO, NOW);
    assert_eq!(rows[0].steps[5].state, Status::Done);
}
