use super::*;
use pg_worker_core::run::chain_record::SUPERVISOR_START_FAILED;

#[path = "admission/retry_lane.rs"]
mod retry_lane;

const SPAWNER_STATE: &str = ".local/state/plangraph";

fn admission_row(feeder: &Feeder, id: &str, run: &str, computer: &str) -> Value {
    let input = fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
    let input: Value = serde_json::from_slice(&input).unwrap();
    json!({"schema":1,"batch_id":id,"writer_run_id":run,"repository":"demo/project",
        "items":[{"key":"plangraph:AAA-1","revision":REVISION}],
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted",
        "claimant":"fixture","epochs":{"plangraph:AAA-1":11},
        "launch_claimed":["plangraph:AAA-1"],
        "computer":computer,"branch":input["card"]["push_ref"],
        "base_commit":input["card"]["batch_steps"]["base"]})
}

fn fake_launcher(feeder: &Feeder, reply: &str) {
    feeder.script("python3", &format!(r#"
case "$*" in
    *'cli ps'*) /bin/cat "$HOME/runs.json" ;;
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
    feeder.script(
        "pg-spawnd",
        r#"
case "$*" in
    'runs --changed-since 0') /bin/cat "$HOME/owner-pages.json" ;;
    'runs --changed-since 1') /bin/cat "$HOME/owner-second-page.json" ;;
    *) exit 1 ;;
esac
"#,
    );
}

/// Project the receipt sent by the feeder onto its local run.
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
fn owner_page(feeder: &Feeder, rows: &[Value]) {
    feeder.write(
        "owner-pages.json",
        json!({"rows":rows,"more":false}).to_string(),
    );
}

/// Pass Git origins through the launch card unless a URL contains user information.
#[test]
fn named_pick_checks_origin_url_user_information() {
    for (origin, allowed) in [
        ("https://example.invalid/demo/project", true),
        ("git@example.invalid:demo/project", true),
        ("https://sample@example.invalid/demo/project", false),
        ("https://:sample@example.invalid/demo/project", false),
    ] {
        let feeder = trial_feeder();
        assert!(pg_worker_core::git_test_support::command(&feeder.at(""))
            .args(["remote", "set-url", "origin", origin])
            .status()
            .unwrap()
            .success());
        let id = pending(&feeder);
        fake_launcher(&feeder, "exit 1");
        if allowed {
            assert_eq!(
                start_pick(&feeder, &id).1["reason"],
                "pick_launch_outcome_unknown"
            );
            let card: Value =
                serde_json::from_slice(&fs::read(feeder.at("card-at-spawn")).unwrap()).unwrap();
            assert_eq!(card["batch_steps"]["origin"], origin);
        } else {
            refuses_pick(&feeder, &id, "touches_secrets");
        }
    }
}

/// A launch reply and admission alone cannot stand in for the owner's pick receipt.
#[test]
fn the_named_pick_sends_its_card_and_requires_the_owners_receipt() {
    let feeder = trial_feeder();
    let rules = "deploy/feeder/house-rules.md";
    feeder.write(
        rules,
        include_str!("../../../../../deploy/feeder/house-rules.md"),
    );
    land_files(&feeder.at(""), &[rules]);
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
    feeder.write("owner-pages.json", r#"{"rows":[],"more":false}"#);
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
    assert!(!typed.items[0].brief.contains("fast-checks.sh"));
    assert!(!typed.items[0].brief.contains("agy-review.sh"));
    assert!(typed.items[0].brief.contains("Final message:"));
    assert!(card["claim_epochs"].is_null());
    assert_eq!(card["batch_id"], id);
    assert_eq!(card["item_keys"], json!(["plangraph:AAA-1"]));
    assert_eq!(card["writer_cap"], 1);
    assert_eq!(card["batch_steps"]["writer_cap"], 1);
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
/// A dispatch with an unknown reply records its booking once.
#[test]
fn a_named_dispatch_books_one_start_even_when_replayed() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    feeder.write("owner-pages.json", r#"{"rows":[],"more":false}"#);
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

/// A lost reply and its retry report the same pending owner without dispatching twice.
#[test]
fn a_waiting_named_dispatch_reports_the_owner_run_when_its_reply_is_lost() {
    use std::time::{Duration, Instant};

    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(
        &feeder,
        r#"
attempt=0
while [ ! -f "$HOME/owner-ready" ] && [ "$attempt" -lt 500 ]; do
    /bin/sleep .02
    attempt=$((attempt + 1))
done
exit 1
"#,
    );
    let run = "run-waiting";
    let reason = "cpu_short fixture pressure";
    let first = std::thread::scope(|scope| {
        let starter = scope.spawn(|| start_pick(&feeder, &id));
        let deadline = Instant::now() + Duration::from_secs(15);
        while !feeder.at("spawns").exists() {
            assert!(!starter.is_finished() && Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut owner = owner_row(&feeder, &id, run, HOST);
        owner["supervisor_started"] = json!(false);
        owner["phase"] = json!("queued");
        owner["capacity_wait"] = json!({"phase":"writer-start","reason":reason});
        write_owner_run(&feeder, &owner);
        owner_page(&feeder, &[owner]);
        feeder.write("owner-ready", "");
        starter.join().unwrap()
    });

    for (code, row) in [first, start_pick(&feeder, &id)] {
        assert_eq!(code, 2, "{row}");
        assert_eq!(row["reason"], "pick_launch_outcome_unknown", "{row}");
        assert_eq!(row["run_id"], run, "{row}");
        assert_eq!(row["wait_reason"], reason, "{row}");
        assert_eq!(row["retry_safe"], true, "{row}");
    }
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// A trial observes the owner before expiry and frees the slot after the run returns its claim.
#[test]
fn trial_reports_a_dispatch_and_settles_its_ended_run() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let run = "run-indispatch";
    let mut owner = owner_row(&feeder, &id, run, HOST);
    write_owner_run(&feeder, &owner);
    owner_page(&feeder, std::slice::from_ref(&owner));
    let row = trial(&feeder);
    assert_eq!(
        row["trial_reason"],
        format!("pick_in_dispatch: {id} {run}"),
        "{row}"
    );
    assert!(row["waiting_pick"].is_null(), "{row}");
    assert!(!feeder
        .at(&format!("{STATE}/runs/{id}/pick-run.json"))
        .exists());

    owner["status"] = json!("failed");
    owner["ended"] = json!(1);
    owner["chain"]["admission.json"]["state"] = json!("released");
    owner["chain"]["admission.json"]["reason"] = json!("claim returned");
    write_owner_run(&feeder, &owner);
    owner_page(&feeder, &[owner]);
    let mut other = item();
    other["key"] = json!("plangraph:AAA-2");
    inventory(&feeder, other);
    let row = trial(&feeder);
    assert_eq!(
        row["waiting_pick"]["items"],
        json!(["plangraph:AAA-2"]),
        "{row}"
    );
    assert!(feeder
        .at(&format!("{STATE}/runs/{id}/pick-run.json"))
        .exists());
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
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
    owner_page(&feeder, &[]);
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
            owner_page(&feeder, &[]);
        } else {
            let mut owner = owner_row(&feeder, &id, "run-interrupted", HOST);
            owner.as_object_mut().unwrap().remove("supervisor_started");
            owner["status"] = json!("failed");
            owner["ended"] = json!(chrono::Utc::now().timestamp());
            owner["chain"]["admission.json"]["state"] = json!("released");
            owner_page(&feeder, &[owner]);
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
    let policy = fs::read_to_string(feeder.at("deploy/feeder/policy.toml")).unwrap();
    feeder.write(
        "deploy/feeder/policy.toml",
        format!("token_budget_per_hour = 1000\nestimate_tokens = 1000\n{policy}"),
    );
    let id = pending(&feeder);
    let computer = HOST;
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
            printf 'Authorization: Bearer %s\n' "$(/bin/cat "$PG_TOKEN_FILE")" |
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
    owner_page(&feeder, std::slice::from_ref(&first));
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
    owner_page(&feeder, &[first, second]);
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

/// The operator may start a named pick with automatic starts disabled. The stop file wins.
#[test]
fn a_named_pick_records_automatic_starts_off_and_respects_the_stop_file() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = false\nstarts_per_hour = 1\nwriters = 1\nprojects = [\"plangraph\"]\n",
    );
    fake_launcher(&feeder, "exit 1");
    feeder.write(".config/plangraph/feeder.off", []);
    refuses_pick(&feeder, &id, "kill_switch");
    fs::remove_file(feeder.at(".config/plangraph/feeder.off")).unwrap();
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    let start = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    let start: Value = serde_json::from_str(start.trim()).unwrap();
    assert_eq!(start["live_setting_hold"], "setting_off", "{start}");
}

/// An interrupted preparation ends without sending the old pick.
#[test]
fn an_interrupted_preparation_ends_without_dispatch() {
    for (state, booked, prior) in [
        ("preparing_dispatch", false, false),
        ("preparing_dispatch", true, false),
        ("withdrawing_dispatch", true, false),
        ("preparing_dispatch", false, true),
    ] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        let path = pick_path(&id);
        let mut pick: Value = serde_json::from_slice(&fs::read(feeder.at(&path)).unwrap()).unwrap();
        pick["state"] = json!(state);
        pick["attempt"] = if state == "withdrawing_dispatch" {
            json!(6)
        } else {
            json!(4)
        };
        pick["start_given_by"] = json!("interrupted-giver");
        feeder.write(&path, pick.to_string());
        let journal = format!("{STATE}/starts.jsonl");
        if booked || prior {
            let input = fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
            let input: Value = serde_json::from_slice(&input).unwrap();
            let attempt = if prior { 2 } else { 4 };
            let row = json!({"at":chrono::Utc::now().timestamp(),"event":"start",
                "status_path":input["card"]["writer_status_path"],"pick_attempt":attempt});
            feeder.write(&journal, format!("{row}\n"));
        }
        fake_launcher(&feeder, "exit 1");
        owner_page(&feeder, &[]);
        for _ in 0..2 {
            let (_, row) = start_pick(&feeder, &id);
            assert_eq!(row["reason"], "not started", "{row}");
        }
        let records = fs::read_to_string(feeder.at(&journal)).unwrap_or_default();
        let events: Vec<Value> = records
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect();
        let events: Vec<_> = events
            .iter()
            .map(|row| row["event"].as_str().unwrap())
            .collect();
        let expected = match (booked, prior) {
            (true, _) => vec!["start", "withdrawn"],
            (false, true) => vec!["start"],
            (false, false) => vec![],
        };
        assert_eq!(events, expected);
        assert!(!feeder.at("spawns").exists());
        assert_ne!(pending(&feeder), id);
    }
}

/// A legacy dispatch with no surviving journal row carries no proof that it was unsent.
#[test]
fn a_legacy_dispatch_with_a_missing_booking_remains_uncertain() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let path = pick_path(&id);
    let mut pick: Value = serde_json::from_slice(&fs::read(feeder.at(&path)).unwrap()).unwrap();
    pick["state"] = json!("dispatching");
    feeder.write(&path, pick.to_string());
    fake_launcher(&feeder, "exit 1");
    owner_page(&feeder, &[]);
    refuses_pick(&feeder, &id, "pick_launch_outcome_unknown");
}

/// A partial owner scan must never link a run before checking later pages for conflicts.
#[test]
fn conflicting_admissions_on_different_pages_do_not_settle_the_pick() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let first = owner_row(&feeder, &id, "run-first", HOST);
    let second = owner_row(&feeder, &id, "run-second", HOST);
    feeder.write(
        "owner-pages.json",
        json!({
            "rows":[first],"more":true,"next_cursor":1
        })
        .to_string(),
    );
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_admission_unavailable"
    );
    fs::remove_file(feeder.at("owner-pages.json")).unwrap();
    feeder.write(
        "owner-second-page.json",
        json!({"rows":[second],"more":false}).to_string(),
    );
    for _ in 0..2 {
        let (code, row) = start_pick(&feeder, &id);
        assert_eq!(code, 2, "{row}");
        assert_eq!(row["reason"], "pick_admission_conflict", "{row}");
    }
    let records = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    assert_eq!(records.lines().count(), 1, "{records}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// A repeat completes an unsent withdrawal and leaves the old pick final.
#[test]
fn an_interrupted_pick_withdrawal_is_completed_once() {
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
        fake_launcher(&feeder, "exit 1");
        assert_eq!(start_pick(&feeder, &id).1["reason"], "not started");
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
            ["start", "withdrawn"]
        );
        assert!(!feeder.at("spawns").exists());
    }
}

/// A local admission for the right key and the wrong revision cannot settle the pick.
#[test]
fn a_local_admission_for_the_wrong_revision_conflicts() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let run = "run-other";
    let computer = HOST;
    let mut owner = owner_row(&feeder, &id, run, computer);
    owner["chain"]["admission.json"]["items"][0]["revision"] = json!("2026-12-26T11:22:00Z");
    owner_page(&feeder, std::slice::from_ref(&owner));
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
    owner_page(&feeder, &[starter]);
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], "pick_launch_outcome_unknown", "{row}");
    write_owner_run(&feeder, &owner);
    feeder.write("show-plangraph:AAA-1", r#"{"key":"plangraph:AAA-1","state":"claimed","claimed_by":"fixture","epoch":11,"lease_until":"2099-01-01T00:00:00Z"}"#);
    owner_page(&feeder, &[owner]);
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["run"]["run_id"], run, "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// A lost reply cannot acknowledge a start after the owner returned its claim.
#[test]
fn a_recovered_start_with_a_returned_claim_is_refused_on_every_request() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let run = "run-released";
    let mut owner = owner_row(&feeder, &id, run, HOST);
    owner["status"] = json!("failed");
    owner["ended"] = json!(1);
    owner["chain"]["admission.json"]["state"] = json!("released");
    owner["chain"]["admission.json"]["reason"] = json!("claim returned");
    write_owner_run(&feeder, &owner);
    owner_page(&feeder, &[owner]);
    for _ in 0..2 {
        let (code, row) = start_pick(&feeder, &id);
        assert_eq!(code, 2, "{row}");
        assert_eq!(row["reason"], "This pick has already started.");
    }
    assert!(feeder
        .at(&format!("{STATE}/runs/{id}/pick-run.json"))
        .is_file());
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// Save the owner record and its chain files alongside a matching page fixture.
fn write_owner_run(feeder: &Feeder, owner: &Value) {
    let run = owner["run_id"].as_str().unwrap();
    let chain = format!("{SPAWNER_STATE}/runs/{run}/chain");
    fs::create_dir_all(feeder.at(&chain)).unwrap();
    for name in ["pick.json", "admission.json"] {
        feeder.write(&format!("{chain}/{name}"), owner["chain"][name].to_string());
    }
    feeder.write(
        &format!("{SPAWNER_STATE}/runs/{run}/record.json"),
        owner.to_string(),
    );
}

/// A lost final CLI reply is replayed while the exact owner epoch remains live.
#[test]
fn a_lost_start_answer_is_replayed_for_the_held_claim() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    let run = "run-replay";
    let owner = owner_row(&feeder, &id, run, HOST);
    owner_page(&feeder, std::slice::from_ref(&owner));
    write_owner_run(&feeder, &owner);
    let chain = format!("{SPAWNER_STATE}/runs/{run}/chain");
    let show = "show-plangraph:AAA-1";
    let mut live = json!({"key":"plangraph:AAA-1","state":"claimed","claimed_by":"fixture","epoch":11,
        "lease_until":"2099-01-01T00:00:00Z"});
    feeder.write(show, live.to_string());
    let lost = start_pick_command(&feeder, &id)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(lost.success());
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["run"]["run_id"], run);
    live["state"] = json!("in_review");
    live.as_object_mut().unwrap().remove("lease_until");
    feeder.write(show, live.to_string());
    let mut admission = owner["chain"]["admission.json"].clone();
    admission["state"] = json!("released");
    admission["reason"] = json!("Keeper no longer renews this lease");
    feeder.write(&format!("{chain}/admission.json"), admission.to_string());
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["run"]["run_id"], run);
    let mut other = item();
    other["key"] = json!("plangraph:AAA-2");
    inventory(&feeder, other);
    assert!(trial(&feeder)["waiting_pick"].is_null());
    live["epoch"] = json!(12);
    feeder.write(show, live.to_string());
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "This pick has already started."
    );
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// Move a previously sent pick past its hour without changing the input files.
fn age_dispatch(feeder: &Feeder, id: &str) {
    let path = pick_path(id);
    let mut pick: Value = serde_json::from_slice(&fs::read(feeder.at(&path)).unwrap()).unwrap();
    pick["created"] = json!("2026-01-01T00:00:00Z");
    pick["expires"] = json!("2026-01-01T01:00:00Z");
    feeder.write(&path, pick.to_string());
}

#[test]
fn a_complete_empty_owner_read_finalizes_an_expired_dispatch_once() {
    let feeder = trial_feeder();
    let policy_path = "deploy/feeder/policy.toml";
    let policy = fs::read_to_string(feeder.at(policy_path)).unwrap();
    feeder.write(
        policy_path,
        format!("token_budget_per_hour = 1000\nestimate_tokens = 1000\n{policy}"),
    );
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    owner_page(&feeder, &[]);
    age_dispatch(&feeder, &id);

    assert!(trial(&feeder)["waiting_pick"].is_null());
    let settled = trial(&feeder);
    assert_eq!(settled["limits"]["tokens_last_hour"], 0, "{settled}");
    assert_eq!(settled["live"]["starts_last_hour"], 1, "{settled}");
    assert_ne!(settled["waiting_pick"]["id"].as_str().unwrap(), id);
    let journal = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    assert_eq!(
        journal.matches(r#""event":"start""#).count(),
        1,
        "{journal}"
    );
    assert_eq!(
        journal.matches(r#""event":"result""#).count(),
        1,
        "{journal}"
    );
    assert!(!journal.contains(r#""event":"withdrawn""#), "{journal}");
    let path = pick_path(&id);
    let final_receipt = fs::read(feeder.at(&path)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&final_receipt).unwrap()["state"],
        "not started"
    );
    assert_eq!(start_pick(&feeder, &id).1["reason"], "not started");
    assert_eq!(fs::read(feeder.at(&path)).unwrap(), final_receipt);
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// A registration interrupted before pick publication blocks only until cleanup completes.
#[test]
fn a_released_registration_without_a_pick_unblocks_the_timer() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    age_dispatch(&feeder, &id);

    let run = "run-incomplete";
    let dir = format!("{SPAWNER_STATE}/runs/{run}");
    fs::create_dir_all(feeder.at(&format!("{dir}/chain"))).unwrap();
    let mut row = json!({"run_id":run,"role":"implement","status":"failed",
        "ended":1,"reason":"batch claim cleanup pending",
        "chain":{"admission.json":admission_row(&feeder, &id, run, HOST)}});
    let publish = |row: &Value| {
        feeder.write(&format!("{dir}/record.json"), row.to_string());
        feeder.write(
            &format!("{dir}/chain/admission.json"),
            row["chain"]["admission.json"].to_string(),
        );
        owner_page(&feeder, std::slice::from_ref(row));
    };
    publish(&row);
    assert!(trial(&feeder)["waiting_pick"].is_null());
    let receipt =
        || serde_json::from_slice::<Value>(&fs::read(feeder.at(&pick_path(&id))).unwrap()).unwrap();
    assert_eq!(receipt()["state"], "dispatching");

    row["chain"]["admission.json"]["state"] = json!("released");
    row["chain"]["admission.json"]["reason"] = json!("claim returned");
    publish(&row);
    assert!(trial(&feeder)["waiting_pick"].is_null());
    assert_eq!(receipt()["state"], "not started");
    assert_ne!(pending(&feeder), id);
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// The timer settles a lost reply for a released owner run without dispatching again.
#[test]
fn the_timer_links_an_expired_dispatch_to_its_ended_owner() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    age_dispatch(&feeder, &id);

    let run = "run-ended";
    let dir = format!("{SPAWNER_STATE}/runs/{run}");
    let mut row = owner_row(&feeder, &id, run, HOST);
    let saved: pg_worker_core::run::chain_record::Receipt<pg_worker_core::run::chain_record::Pick> =
        serde_json::from_slice(&fs::read(feeder.at(&pick_path(&id))).unwrap()).unwrap();
    row["chain"]["pick.json"] = json!(saved.for_run(run));
    row["chain"]["admission.json"]["state"] = json!("released");
    row["chain"]["admission.json"]["reason"] = json!("claim returned");
    row["status"] = json!("refused");
    row["ended"] = json!(1);
    fs::create_dir_all(feeder.at(&format!("{dir}/chain"))).unwrap();
    for name in ["pick.json", "admission.json"] {
        feeder.write(
            &format!("{dir}/chain/{name}"),
            row["chain"][name].to_string(),
        );
    }
    feeder.write(&format!("{dir}/record.json"), row.to_string());
    owner_page(&feeder, &[row]);

    trial(&feeder);
    let answer: Value = serde_json::from_slice(
        &fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-run.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(answer["run_id"], run);
    let starts = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    assert_eq!(starts.matches(r#""event":"result""#).count(), 1, "{starts}");
    assert!(starts.contains(r#""run_id":"run-ended""#), "{starts}");
    assert_ne!(pending(&feeder), id);
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

#[test]
fn an_incomplete_owner_read_keeps_an_expired_dispatch_waiting() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(&feeder, "exit 1");
    assert_eq!(
        start_pick(&feeder, &id).1["reason"],
        "pick_launch_outcome_unknown"
    );
    age_dispatch(&feeder, &id);
    feeder.write(
        "owner-pages.json",
        r#"{"rows":[],"more":true,"next_cursor":1}"#,
    );
    let row = trial(&feeder);
    assert!(row["waiting_pick"].is_null(), "{row}");
    let receipt: Value =
        serde_json::from_slice(&fs::read(feeder.at(&pick_path(&id))).unwrap()).unwrap();
    assert_eq!(receipt["state"], "dispatching");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

#[test]
fn a_definitive_refusal_stays_pending_while_the_owner_holds_an_unresolved_claim() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fake_launcher(
        &feeder,
        r#"printf '{"run_id":"run-refused","status":"refused","reason":"fixture refusal"}'; exit 2"#,
    );
    owner_page(&feeder, &[]);
    let show = "show-plangraph:AAA-1";
    feeder.write(
        show,
        r#"{"key":"plangraph:AAA-1","state":"claimed","claimed_by":"fixture","epoch":11}"#,
    );
    assert_eq!(start_pick(&feeder, &id).1["reason"], "fixture refusal");
    let path = pick_path(&id);
    let receipt = || serde_json::from_slice::<Value>(&fs::read(feeder.at(&path)).unwrap()).unwrap();
    assert_eq!(receipt()["state"], "refused_pending_owner");
    feeder.write(
        show,
        r#"{"key":"plangraph:AAA-1","state":"open","epoch":11}"#,
    );
    assert_eq!(start_pick(&feeder, &id).1["reason"], "fixture refusal");
    assert_eq!(receipt()["state"], "refused");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

#[test]
fn the_named_start_checks_the_spawner_login_even_when_the_feeder_login_can_claim() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture-feeder","role":"worker","projects":["plangraph"]}"#,
    );
    feeder.write(
        "whoami-claim.json",
        r#"{"name":"fixture-spawner","role":"spawner","projects":["plangraph"]}"#,
    );
    refuses_pick(
        &feeder,
        &id,
        "The local spawner login does not have permission to claim this item.",
    );
}
