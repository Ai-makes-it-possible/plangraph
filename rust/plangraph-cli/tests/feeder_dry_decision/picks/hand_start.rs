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

/// An item that another run claimed after the pick was stored is refused with its reason before
/// any booking or spawn.
#[test]
fn hand_start_refuses_an_item_another_run_claimed() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    for file in ["ready.json", "snapshot.json"] {
        let mut inventory: Value =
            serde_json::from_slice(&fs::read(feeder.at(file)).unwrap()).unwrap();
        for row in inventory["items"].as_array_mut().unwrap() {
            if row["key"] == "plangraph:AAA-1" {
                row["state"] = json!("claimed");
                row["claimed_by"] = json!("another-run");
                row["epoch"] = json!(11);
            }
        }
        feeder.write(file, inventory.to_string());
    }
    let reason = start_refusal(&feeder, tick["waiting_pick"]["id"].as_str().unwrap());
    assert_eq!(reason, "item_claimed");
    assert!(!feeder.at(STATE).join("starts.jsonl").exists());
}

/// A pick past its valid_until is refused as expired before any booking or spawn.
#[test]
fn hand_start_refuses_a_pick_past_its_window() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    let path = feeder.at(STATE).join("waiting-pick");
    let mut sealed: pg_worker_core::run::chain_record_pick::Sealed =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut pick = sealed.pick.take().unwrap();
    pick.valid_until = chrono::Utc::now().timestamp() - 1;
    pick.made = pick.valid_until - 3600;
    let expired =
        pg_worker_core::run::chain_record_pick::Sealed::new(sealed.observed.unwrap(), Ok(pick));
    fs::write(&path, serde_json::to_vec(&expired).unwrap()).unwrap();
    assert_eq!(
        start_refusal(&feeder, tick["waiting_pick"]["id"].as_str().unwrap()),
        "pick_expired"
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
    let output = start_pick(&feeder, id)
        .env("FIXTURE_RECEIPT", "answer cut off")
        .output()
        .unwrap();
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

/// One pick goes from selection through its booking and a stub spawner into batch admission, with
/// the card the spawner was given, and ends as one booked and answered start.
#[test]
fn a_selected_pick_starts_and_passes_batch_admission_with_the_spawned_card() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    let id = tick["waiting_pick"]["id"].as_str().unwrap().to_owned();
    // The stub answers as the owner does: the booked run and the report path it was given.
    feeder.write(
        "on-spawn",
        r#"card=$(/bin/tr -d '\n ' < "$HOME/card-at-spawn")
run=$(printf '%s' "$card" | /bin/sed 's/.*"feeder_pick_run":"\([^"]*\)".*/\1/')
status=$(printf '%s' "$card" | /bin/sed 's/.*"writer_status_path":"\([^"]*\)".*/\1/')
batch=$(printf '%s' "$card" | /bin/sed 's/.*"batch_id":"\([^"]*\)".*/\1/')
FIXTURE_RECEIPT="{\"status\":\"running\",\"base_admitted\":true,\"role\":\"implement\",\"run_kind\":\"native-codex\",\"run_id\":\"$run\",\"writer_status_path\":\"$status\",\"feeder_pick_id\":\"$batch\",\"item_keys\":[\"plangraph:AAA-1\"]}"
"#,
    );
    let output = start_pick(&feeder, &id).output().unwrap();
    let row: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(row["decision"], "started_pick", "{row}");
    let rows = fs::read_to_string(feeder.at(STATE).join("starts.jsonl")).unwrap();
    let events: Vec<Value> = rows
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events
            .iter()
            .map(|event| event["event"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["start", "result"]
    );
    // Registration presents this very card to batch admission, which must accept it.
    let card = fs::read(feeder.at("card-at-spawn")).unwrap();
    let card_json: Value = serde_json::from_slice(&card).unwrap();
    assert_eq!(
        card_json["writer_status_path"], events[0]["status_path"],
        "{card_json}"
    );
    assert_eq!(card_json["batch_reason"], "no-related-ready-item");
    feeder.script("pg-spawnd", "echo '{\"admitted\":true}'");
    let mut admit = feeder
        .command()
        .args(["batch", "admit", "--repo"])
        .arg(feeder.at(""))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut admit.stdin.take().unwrap(), &card).unwrap();
    let admitted = admit.wait_with_output().unwrap();
    assert!(
        admitted.status.success(),
        "{}",
        String::from_utf8_lossy(&admitted.stderr)
    );
}

/// A whole-roster pick is booked once and the card it spawned passes batch admission.
#[test]
fn a_roster_pick_starts_and_passes_batch_admission() {
    let feeder = trial_feeder();
    add_second_member(&feeder);
    let tick = response(&mut trial(&feeder));
    let id = tick["waiting_pick"]["id"].as_str().unwrap().to_owned();
    feeder.write(
        "on-spawn",
        r#"card=$(/bin/tr -d '\n ' < "$HOME/card-at-spawn")
run=$(printf '%s' "$card" | /bin/sed 's/.*"feeder_pick_run":"\([^"]*\)".*/\1/')
status=$(printf '%s' "$card" | /bin/sed 's/.*"writer_status_path":"\([^"]*\)".*/\1/')
batch=$(printf '%s' "$card" | /bin/sed 's/.*"batch_id":"\([^"]*\)".*/\1/')
FIXTURE_RECEIPT="{\"status\":\"running\",\"base_admitted\":true,\"role\":\"implement\",\"run_kind\":\"native-codex\",\"run_id\":\"$run\",\"writer_status_path\":\"$status\",\"feeder_pick_id\":\"$batch\",\"item_keys\":[\"plangraph:AAA-1\",\"plangraph:AAA-2\"]}"
"#,
    );
    let output = start_pick(&feeder, &id).output().unwrap();
    let row: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    assert_eq!(row["decision"], "started_pick", "{row}");
    let rows = fs::read_to_string(feeder.at(STATE).join("starts.jsonl")).unwrap();
    let events: Vec<Value> = rows
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events[0]["items"],
        json!(["plangraph:AAA-1", "plangraph:AAA-2"])
    );
    let card = fs::read(feeder.at("card-at-spawn")).unwrap();
    feeder.script("pg-spawnd", "echo '{\"admitted\":true}'");
    let mut admit = feeder
        .command()
        .args(["batch", "admit", "--repo"])
        .arg(feeder.at(""))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut admit.stdin.take().unwrap(), &card).unwrap();
    let admitted = admit.wait_with_output().unwrap();
    assert!(
        admitted.status.success(),
        "{}",
        String::from_utf8_lossy(&admitted.stderr)
    );
}
