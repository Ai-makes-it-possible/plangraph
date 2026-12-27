use super::*;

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
    let mut claim = admission_row(&feeder, &id, run, computer);
    claim["items"][0]["revision"] = json!("2026-12-26T11:22:00Z");
    feeder.write("owner-pages.json", json!({"local":{"rows":[],"more":false},
        "hosts":{computer:{"rows":[{"run_id":run,"host":computer,"role":"implement","status":"running",
            "supervisor_pid":123,"chain":{"admission.json":claim}}],"more":false}}}).to_string());
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], "pick_admission_conflict", "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}
