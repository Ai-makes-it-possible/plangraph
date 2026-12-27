use super::*;
use pg_worker_core::run::chain_record::SUPERVISOR_START_FAILED;

const SPAWNER_STATE: &str = ".local/state/plangraph";

fn admission_row(feeder: &Feeder, id: &str, run: &str, computer: &str) -> Value {
    let input = fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
    let input: Value = serde_json::from_slice(&input).unwrap();
    json!({"schema":1,"batch_id":id,"writer_run_id":run,"repository":"demo/project",
        "items":[{"key":"plangraph:AAA-1","revision":REVISION}],
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted",
        "claimant":"fixture","epochs":{"plangraph:AAA-1":11},
        "launch_claimed":["plangraph:AAA-1"],
        "computer":computer,"branch":"refs/heads/lane/feeder-aaa-1",
        "base_commit":input["card"]["base_ref"]})
}

fn fake_launcher(feeder: &Feeder, reply: &str) {
    feeder.script("python3", &format!(r#"
case "$*" in
    *'cli ps'*) /bin/cat "$HOME/runs.json" ;;
    *'cli runs'*)
        /bin/cat "$HOME/owner-pages.json" ;;
    *'cli spawn'*)
        [ -z "$PLANGRAPH_OVERFLOW_HOSTS" ] || exit 1
        for arg do
            case "$arg" in @*) /bin/cp "${{arg#@}}" "$HOME/card-at-spawn" ;; esac
        done
        printf 'spawn\n' >> "$HOME/spawns"
        {reply} ;;
    *fetch_snapshot_rows*)
        printf '[{{"provider":"codex","window_key":"w","remaining_percentage":80,"created_at":%s}}]' "$FIXTURE_TIME" ;;
    *) exit 1 ;;
esac
"#));
}

/// Project the receipt sent by the feeder onto its placed owner run.
fn owner_row(feeder: &Feeder, id: &str, run: &str, computer: &str) -> Value {
    let card: Value =
        serde_json::from_slice(&fs::read(feeder.at("card-at-spawn")).unwrap()).unwrap();
    let mut pick = card["chain_pick"].clone();
    pick["writer_run_id"] = json!(run);
    json!({"run_id":run,"host":computer,"role":"implement","run_kind":"native-codex",
        "status":"running","supervisor_started":true,
        "chain":{"admission.json":admission_row(feeder, id, run, computer),"pick.json":pick}})
}

/// Give the feeder the owner's lifecycle projection for these runs.
fn owner_page(feeder: &Feeder, computer: &str, rows: &[Value]) {
    feeder.write(
        "owner-pages.json",
        json!({"local":{"rows":[],"more":false},
        "hosts":{computer:{"rows":rows,"more":false}}})
        .to_string(),
    );
}

/// A launch reply and admission alone cannot stand in for the owner's pick receipt.
#[test]
fn the_named_pick_sends_its_card_and_requires_the_owners_receipt() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let run = "run-admitted";
    let dir = format!("{SPAWNER_STATE}/runs/{run}");
    fs::create_dir_all(feeder.at(&format!("{dir}/chain"))).unwrap();
    feeder.write(
        &format!("{dir}/chain/admission.json"),
        admission_row(&feeder, &id, run, HOST).to_string(),
    );
    fake_launcher(
        &feeder,
        r#"printf '{"run_id":"run-admitted","status":"running","role":"implement","host":"fixture-writer"}'"#,
    );
    feeder.write(
        "owner-pages.json",
        r#"{"local":{"rows":[],"more":false},"hosts":{}}"#,
    );
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], "pick_admission_pending", "{row}");
    let card: Value =
        serde_json::from_slice(&fs::read(feeder.at("card-at-spawn")).unwrap()).unwrap();
    let input =
        fs::read_to_string(feeder.at(format!("{STATE}/runs/{id}/pick-input.json").as_str()))
            .unwrap();
    let input: Value = serde_json::from_str(&input).unwrap();
    let typed = pg_worker_core::writer_batch_input::decode(input["brief"].as_str().unwrap())
        .expect("pick brief declares an exact roster")
        .unwrap();
    assert_eq!(typed.items.len(), 1);
    assert_eq!(typed.items[0].key, "plangraph:AAA-1");
    assert!(card["claim_epochs"].is_null());
    assert_eq!(card["batch_id"], id);
    assert_eq!(card["item_keys"], json!(["plangraph:AAA-1"]));
    assert_eq!(card["pick_digest"].as_str().unwrap().len(), 64);
    assert_eq!(card["chain_pick"]["start_given_by"], "fixture");
    assert!(!feeder.at(&format!("{dir}/chain/pick.json")).exists());
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert!(!feeder.at("claims").exists());
}
/// A dispatch with an unknown reply consumes its hourly place and a replay adds no charge.
#[test]
fn a_named_dispatch_counts_once_toward_the_hourly_limit() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = true\ndecision = \"D-1\"\nstarts_per_hour = 1\nwriters = 1\nprojects = [\"plangraph\"]\n",
    );
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    feeder.write(
        "owner-pages.json",
        r#"{"local":{"rows":[],"more":false},"hosts":{}}"#,
    );
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let starts = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    assert_eq!(
        starts
            .lines()
            .filter(|line| line.contains(r#""event":"start""#))
            .count(),
        1
    );
}

/// A refusal remains definitive across an owner-page outage with no admission.
#[test]
fn a_refusal_survives_an_owner_page_outage() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(
        &feeder,
        r#"printf '{"run_id":"run-refused","status":"refused","reason":"fixture launch refused"}'; exit 2"#,
    );
    let (code, refusal) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{refusal}");
    assert_eq!(refusal["reason"], "fixture launch refused", "{refusal}");
    owner_page(&feeder, HOST, &[]);
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row, refusal);
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// An unavailable journal leaves the dispatch recoverable.
#[test]
fn an_interrupted_pick_settlement_before_the_result_write() {
    check_interrupted_settlement(false);
}

/// A committed result can finish settlement without recording a second result.
#[test]
fn an_interrupted_pick_settlement_after_the_result_write() {
    check_interrupted_settlement(true);
}

/// Exercise both a refused launch and a verified unstarted owner run.
fn check_interrupted_settlement(recorded: bool) {
    for (refused, reason) in [
        (false, SUPERVISOR_START_FAILED),
        (true, "fixture launch refused"),
    ] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        let initial_reason = if refused {
            fake_launcher(
                &feeder,
                r#"printf '{"run_id":"run-refused","status":"refused","reason":"fixture launch refused"}'; exit 2"#,
            );
            reason
        } else {
            fake_launcher(&feeder, "exit 1");
            "pick_launch_outcome_unknown"
        };
        assert_eq!(start_pick(&feeder, &id).1["reason"], initial_reason);
        if refused {
            owner_page(&feeder, HOST, &[]);
        } else {
            let mut owner = owner_row(&feeder, &id, "run-interrupted", HOST);
            owner.as_object_mut().unwrap().remove("supervisor_started");
            owner["status"] = json!("failed");
            owner["ended"] = json!(chrono::Utc::now().timestamp());
            owner["chain"]["admission.json"]["state"] = json!("released");
            owner_page(&feeder, HOST, &[owner]);
        }

        let journal = format!("{STATE}/starts.jsonl");
        let initial = fs::read_to_string(feeder.at(&journal)).unwrap();
        let start: Value = serde_json::from_str(initial.trim()).unwrap();
        if recorded {
            // Keep the committed journal and restore the receipt from before settlement.
            let path = pick_path(&id);
            let dispatch = fs::read(feeder.at(&path)).unwrap();
            assert_eq!(start_pick(&feeder, &id).1["reason"], reason);
            feeder.write(&path, dispatch);
        } else {
            feeder.write(&journal, "unreadable");
            assert_eq!(
                start_pick(&feeder, &id).1["reason"],
                "start_record_unreadable"
            );
            feeder.write(&journal, initial);
        }
        feeder.write(".config/plangraph/feeder.off", []);
        assert_eq!(start_pick(&feeder, &id).1["reason"], reason);
        assert_eq!(
            start_pick(&feeder, &id).1["reason"],
            if refused { reason } else { "kill_switch" }
        );
        let records = fs::read_to_string(feeder.at(&journal)).unwrap();
        let results: Vec<Value> = records
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == "result")
            .collect();
        assert_eq!(results.len(), 1, "{records}");
        assert_eq!(results[0]["error"], reason);
        assert_eq!(results[0]["status_path"], start["status_path"]);
        assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    }
}

/// A lost reply for a terminal run without a supervisor permits just one retry.
#[test]
fn a_terminal_run_without_a_supervisor_allows_one_retry() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let computer = "fixture-remote";
    let mut returned = item();
    returned["epoch"] = json!(11);
    returned["updated_at"] = json!("2026-01-01T00:02:00Z");
    let mut claimed = returned.clone();
    claimed["state"] = json!("claimed");
    claimed["claimed_by"] = json!("fixture");
    claimed["updated_at"] = json!("2026-01-01T00:01:00Z");
    feeder.write("ready-after-claim-11", r#"{"items":[]}"#);
    feeder.write(
        "snapshot-after-claim-11",
        json!({"items":[claimed]}).to_string(),
    );
    feeder.write(
        "inventory-after-release-11",
        json!({"items":[returned]}).to_string(),
    );
    fake_launcher(
        &feeder,
        r#"
        [ -f "$HOME/return-reply" ] && exit 1
        keeper() {
            printf 'Authorization: Bearer %s\n' "$(/bin/cat "$PG_FEEDER_TOKEN_FILE")" |
                curl --write-out "$(printf '\n%%{http_code}\n%%{content_type}\n%%{size_download}')" \
                    --data "$2" "http://fixture.invalid/v1/$1?fmt=json"
        }
        keeper claim '{"key":"plangraph:AAA-1"}' > "$HOME/claim-reply" || exit 3
        /bin/cp "$HOME/snapshot.json" "$HOME/claimed-at-spawn"
        keeper release '{"key":"plangraph:AAA-1","epoch":11}' > "$HOME/return-reply" || exit 3
        exit 1
        "#,
    );
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let claimed_at_spawn: Value =
        serde_json::from_slice(&fs::read(feeder.at("claimed-at-spawn")).unwrap()).unwrap();
    assert_eq!(claimed_at_spawn["items"][0], claimed);
    let after_return: Value =
        serde_json::from_slice(&fs::read(feeder.at("snapshot.json")).unwrap()).unwrap();
    assert_eq!(after_return["items"][0], returned);
    assert!(!feeder.at("held-11").exists());

    let failed = |run| {
        let mut row = owner_row(&feeder, &id, run, computer);
        row.as_object_mut().unwrap().remove("supervisor_started");
        row["status"] = json!("failed");
        row["ended"] = json!(chrono::Utc::now().timestamp());
        row["reason"] = json!("fixture startup diagnostic");
        row["chain"]["admission.json"]["state"] = json!("released");
        row
    };
    let first = failed("run-first");
    owner_page(&feeder, computer, std::slice::from_ref(&first));
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "native worker launch failed"
    );
    let mut edited = returned.clone();
    edited["title"] = json!("Changed by another Keeper writer");
    edited["updated_at"] = json!("2026-01-01T00:03:00Z");
    inventory(&feeder, edited);
    assert_eq!(start_pick(&feeder, &id).1["reason"], "item_changed");
    inventory(&feeder, returned);
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );

    let second = failed("run-second");
    owner_page(&feeder, computer, &[first, second]);
    for _ in 0..2 {
        assert_eq!(
            start_pick(&feeder, &id).1["reason"],
            "native worker launch failed"
        );
    }
    assert_eq!(
        fs::read_to_string(feeder.at("spawns")).unwrap(),
        "spawn\nspawn\n"
    );
}

/// A repeat completes an unsent withdrawal before checking the hourly budget.
#[test]
fn an_interrupted_pick_withdrawal_is_completed_before_retry() {
    for withdrew in [false, true] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        let path = pick_path(&id);
        let mut pick: Value = serde_json::from_slice(&fs::read(feeder.at(&path)).unwrap()).unwrap();
        pick["state"] = json!("withdrawing");
        pick["attempt"] = json!(3);
        pick["start_given_by"] = json!("fixture");
        feeder.write(&path, pick.to_string());
        let input = fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
        let input: Value = serde_json::from_slice(&input).unwrap();
        let status = &input["card"]["writer_status_path"];
        let journal = format!("{STATE}/starts.jsonl");
        let at = chrono::Utc::now().timestamp();
        let mut rows = vec![json!({"at":at,"event":"start","status_path":status})];
        if withdrew {
            rows.push(json!({"at":at,"event":"withdrawn","status_path":status}));
        }
        feeder.write(
            &journal,
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        );
        feeder.write(
            ".config/plangraph/feeder-live.toml",
            "live = true\ndecision = \"D-1\"\nstarts_per_hour = 1\nwriters = 1\nprojects = [\"plangraph\"]\n",
        );
        fake_launcher(&feeder, "exit 1");
        assert_eq!(
            start_pick(&feeder, &id).1["reason"],
            "pick_launch_outcome_unknown"
        );
        let records = fs::read_to_string(feeder.at(&journal)).unwrap();
        let events: Vec<Value> = records
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect();
        assert_eq!(
            events
                .iter()
                .map(|row| row["event"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["start", "withdrawn", "start"]
        );
        assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    }
}

/// A fetched admission for the right key and the wrong revision cannot settle the pick.
#[test]
fn a_remote_admission_for_the_wrong_revision_conflicts() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let run = "run-other";
    let computer = "fixture-remote";
    let mut owner = owner_row(&feeder, &id, run, computer);
    owner["chain"]["admission.json"]["items"][0]["revision"] = json!("2026-12-26T11:22:00Z");
    owner_page(&feeder, computer, std::slice::from_ref(&owner));
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], "pick_admission_conflict", "{row}");
    owner["chain"]["admission.json"]["items"][0]["revision"] = json!(REVISION);
    let mut starter = owner.clone();
    starter
        .as_object_mut()
        .unwrap()
        .remove("supervisor_started");
    starter["registration_starter_pid"] = json!(451);
    starter["supervisor_pid"] = json!(451);
    owner_page(&feeder, computer, &[starter]);
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], "pick_launch_outcome_unknown", "{row}");
    owner_page(&feeder, computer, &[owner]);
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["run"]["run_id"], run, "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}
