use super::*;

/// Ask the hand command to start the named pick using the timer's fixture inputs.
fn start_pick(feeder: &Feeder, id: &str) -> Command {
    let mut command = feeder.command();
    command
        .args([
            "feed",
            "start-pick",
            id,
            "--policy",
            "policy.toml",
            "--house-rules",
            "rules.md",
        ])
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            feeder.at("bin/ci-provider"),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            feeder.at("bin/landing-provider"),
        );
    command
}

/// The named route reports the precise refusal before asking the spawner.
fn start_refusal(feeder: &Feeder, id: &str) -> String {
    let output = start_pick(feeder, id).output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let row: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(row["decision"], "refused", "{row}");
    assert!(!feeder.at("spawns").exists());
    row["reason"].as_str().unwrap().to_owned()
}

/// A stored pick cannot be dispatched after the trial setting goes away.
#[test]
fn hand_start_requires_trial_setting() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    fs::remove_file(feeder.at(LIVE)).unwrap();
    assert_eq!(
        start_refusal(&feeder, tick["waiting_pick"]["id"].as_str().unwrap()),
        "no_setting"
    );
}

/// The effective push address gets the same credential check at start as at selection.
#[test]
fn hand_start_checks_credentials_again() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    git(
        &feeder,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://fixture@example.invalid/demo/project",
        ],
    );
    assert!(
        start_refusal(&feeder, tick["waiting_pick"]["id"].as_str().unwrap())
            .contains("touches_secrets")
    );
}

/// A changed provider is reported by field without starting or booking the pick.
#[test]
fn hand_start_names_the_changed_origin_field() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    git(
        &feeder,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://example.invalid/demo/project.git",
        ],
    );
    assert!(
        start_refusal(&feeder, tick["waiting_pick"]["id"].as_str().unwrap())
            .contains("origin_urls")
    );
    assert!(!feeder.at(STATE).join("starts.jsonl").exists());
}

/// A stop placed after selection holds the previously stored ID.
#[test]
fn hand_start_rechecks_the_stop_file() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    feeder.write(".config/plangraph/feeder.off", "");
    assert_eq!(
        start_refusal(&feeder, tick["waiting_pick"]["id"].as_str().unwrap()),
        "kill_switch"
    );
}

/// The transport returns the owning computer's refusal sentence verbatim.
#[test]
fn hand_start_preserves_an_owner_refusal() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    let sentence =
        "The writer on fixture-owner still owns this item. Ask it before starting again.";
    let output = start_pick(&feeder, tick["waiting_pick"]["id"].as_str().unwrap())
        .env(
            "FIXTURE_RECEIPT",
            json!({"status":"refused", "run_id":"run-refusal", "reason":sentence}).to_string(),
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let row: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(row["reason"], sentence);
}

/// A live receipt from an unrelated run cannot settle the booked start.
#[test]
fn hand_start_refuses_an_unbound_receipt() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    let output = start_pick(&feeder, tick["waiting_pick"]["id"].as_str().unwrap())
        .env(
            "FIXTURE_RECEIPT",
            r#"{"status":"running","run_id":"run-unrelated","role":"implement"}"#,
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let row: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(row["reason"], "pick_receipt_mismatch");
    let starts = fs::read_to_string(feeder.at(STATE).join("starts.jsonl")).unwrap();
    assert!(!starts.contains("run-unrelated"), "{starts}");
}

/// An ambiguous owner response blocks a second call and identifies the booked run.
#[test]
fn hand_start_a_second_time_names_the_booked_run() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    let id = tick["waiting_pick"]["id"].as_str().unwrap();
    let output = start_pick(&feeder, id).output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let starts = fs::read_to_string(feeder.at(STATE).join("starts.jsonl")).unwrap();
    let booked: Value = serde_json::from_str(starts.lines().next().unwrap()).unwrap();
    let second = start_pick(&feeder, id).output().unwrap();
    assert_eq!(second.status.code(), Some(2), "{second:?}");
    let row: Value =
        serde_json::from_slice(&second.stdout).unwrap_or_else(|_| panic!("{second:?}"));
    assert!(
        row["reason"]
            .as_str()
            .unwrap()
            .contains(booked["run_id"].as_str().unwrap()),
        "{row}"
    );
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}
