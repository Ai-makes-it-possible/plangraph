//! Real starts by the public command: off by default, per-computer limits and the start record.

use super::feeder_safety_support::{tick_row, Feeder, MARKER, STATE};
use serde_json::{json, Value};
use std::fs;

const SETTING: &str = ".config/plangraph/feeder-live.toml";
const SPAWNED: &str = r#"{"run_id":"run-live","status":"running"}"#;
const ON: &str = "live = true\ndecision = \"D-7711\"\nstarts_per_hour = 4\nwriters = 2\nprojects = [\"plangraph\"]\n";
/// The policy of the checkout the unit runs in; a tick takes it without `--policy`.
const POLICY: &str = "deploy/feeder/policy.toml";

/// A computer whose checkout names `live_host` in its policy; `None` leaves the value out.
fn computer(host: &'static str, live_host: Option<&str>) -> Feeder {
    let feeder = Feeder::new(host);
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    let named = live_host.map_or_else(String::new, |value| format!("live_host = {value}\n"));
    fs::create_dir_all(feeder.at("deploy/feeder")).unwrap();
    feeder.write(POLICY, format!("{named}{policy}"));
    feeder
}

/// The one computer that may start writers.
pub(super) fn live_computer() -> Feeder {
    computer("fixture-writer", Some("\"fixture-writer\""))
}

/// Run the installed public command the way the shipped unit does.
fn scheduled(feeder: &Feeder) -> (i32, Value) {
    let output = feeder
        .command()
        .args(["feed", "--once", "--house-rules", "rules.md"])
        .args(["--record-shadow", "--live-facts"])
        .env("FIXTURE_RECEIPT", SPAWNED)
        .output()
        .unwrap();
    assert!(!feeder.at("unexpected").exists(), "{output:?}");
    (output.status.code().unwrap(), tick_row(&output))
}

fn starts(feeder: &Feeder) -> Vec<Value> {
    let name = format!("{STATE}/starts.jsonl");
    if !feeder.at(&name).exists() {
        return Vec::new();
    }
    feeder.rows(&name)
}

/// A tick that may not start evaluates and records, and changes nothing.
fn assert_stays_dry(feeder: &Feeder, held_by: &str) {
    let (exit, row) = scheduled(feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["dry_run"], true, "{row}");
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert_eq!(row["live"]["held_by"], held_by, "{row}");
    assert!(feeder.at(STATE).join("shadow.json").exists());
    for file in ["claims", "releases", "spawns"] {
        assert!(!feeder.at(file).exists(), "{held_by}: {file}");
    }
    assert!(starts(feeder).is_empty(), "{held_by}");
}

/// Without a usable setting that names a decision, the computer is off.
#[test]
fn a_computer_without_a_complete_setting_stays_dry() {
    for (setting, held_by) in [
        (None, "no_setting"),
        (Some("live = true\n".to_owned()), "setting_invalid"),
        (
            Some(ON.replace("live = true", "live = false")),
            "setting_off",
        ),
        (
            Some(ON.replace("decision = \"D-7711\"\n", "")),
            "no_decision",
        ),
        (Some(ON.replace("D-7711", "soon")), "no_decision"),
        (Some(format!("{ON}extra = 1\n")), "setting_invalid"),
    ] {
        let feeder = live_computer();
        if let Some(setting) = setting {
            feeder.write(SETTING, setting);
        }
        assert_stays_dry(&feeder, held_by);
    }
    let feeder = live_computer();
    fs::create_dir(feeder.at(SETTING)).unwrap();
    assert_stays_dry(&feeder, "setting_unreadable");
}

/// The kill switch wins over a setting that allows starts.
#[test]
fn the_kill_switch_is_stronger_than_the_setting() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(MARKER, "");
    assert_stays_dry(&feeder, "kill_switch");
}

/// A real start needs the free capacity of this computer, not a facts file.
#[test]
fn a_start_without_live_facts_stays_dry() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    let output = feeder
        .feed_command()
        .args(["--facts", "facts.json"])
        .output()
        .unwrap();
    let row = tick_row(&output);
    assert_eq!(row["dry_run"], true, "{row}");
    assert_eq!(row["live"]["held_by"], "live_facts_required", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// A permitted start launches once and writes down what was started and what was read.
#[test]
fn a_permitted_start_is_launched_and_written_down() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(row["dry_run"], false, "{row}");
    assert_eq!(row["live"]["writers"], 2, "{row}");
    assert!(feeder.at("spawns").exists());
    let rows = starts(&feeder);
    assert_eq!(rows.len(), 2, "{rows:?}");
    let start = &rows[0];
    assert_eq!(start["event"], "start");
    assert_eq!(start["computer"], "fixture-writer");
    assert_eq!(
        start["items"],
        json!(["plangraph:AAA-1", "plangraph:AAA-2"])
    );
    assert_eq!(start["decision"], "D-7711");
    assert_eq!(start["reason"], "ready item with priority 20");
    for field in ["free_memory_bytes", "free_disk_bytes", "cpus"] {
        assert!(
            start[field].as_u64().is_some_and(|n| n > 0),
            "{field}: {start}"
        );
    }
    assert!(start.get("free_cpus").is_some(), "{start}");
    assert!(start["status_path"]
        .as_str()
        .unwrap()
        .ends_with("status.txt"));
    assert_eq!(rows[1]["event"], "result");
    assert_eq!(rows[1]["run_id"], "run-live");
    assert_eq!(rows[1]["status_path"], start["status_path"]);
    let shadow: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap()).unwrap();
    assert_eq!(shadow[0]["outcome"], "proposed", "{shadow}");
    assert_eq!(shadow[0]["batches"][0][0], "plangraph:AAA-1");
}

/// A used-up hourly budget and an unreadable record both stop before any claim.
#[test]
fn starts_per_hour_stop_before_a_claim() {
    let now = chrono::Utc::now().timestamp();
    let start = |age: i64| json!({"at":now-age,"event":"start"}).to_string() + "\n";
    let feeder = live_computer();
    feeder.write(
        SETTING,
        ON.replace("starts_per_hour = 4", "starts_per_hour = 2"),
    );
    let used = start(3500) + &start(1);
    feeder.write(&format!("{STATE}/starts.jsonl"), &used);
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["reason"], "starts_per_hour:2/2", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());

    feeder.write(&format!("{STATE}/starts.jsonl"), start(3601) + &start(1));
    assert_eq!(scheduled(&feeder).1["decision"], "spawned");

    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write(&format!("{STATE}/starts.jsonl"), "{torn");
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["reason"], "start_record_unreadable", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// Writers at the same time count every writer of this computer, a parked one too.
#[test]
fn writers_at_the_same_time_include_parked_writers() {
    let feeder = live_computer();
    feeder.write(SETTING, ON.replace("writers = 2", "writers = 1"));
    feeder.write(
        "runs.json",
        json!({"runs":[{"run_id":"run-parked","role":"implement","status":"running",
            "host":"fixture-writer","writer_place_released":true}]})
        .to_string(),
    );
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["reason"], "max_writers", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// Only listed projects are taken.
#[test]
fn an_unlisted_project_is_never_started() {
    let feeder = live_computer();
    feeder.write(SETTING, ON.replace("[\"plangraph\"]", "[\"demo\"]"));
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "idle", "{row}");
    assert_eq!(row["skipped"][0]["reason"], "project_not_listed", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// The switch set while a start is being prepared still stops it, and the claims go back.
#[test]
fn the_switch_stops_a_start_that_is_already_claimed() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    feeder.write("off-on-claim", "");
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["reason"], "kill_switch", "{row}");
    assert!(!feeder.at("spawns").exists());
    assert_eq!(feeder.rows("releases").len(), 2);
    assert!(starts(&feeder).is_empty());
}

/// A ready list whose lower-priority item already has a landed part.
const PARTLY_LANDED: &str = r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},{"key":"plangraph:AAA-2","state":"open","priority":10,"note":"Missing (the second half)"}]}"#;

/// The started item of a project goes before a new one of higher priority.
#[test]
fn a_started_item_goes_before_a_new_one() {
    let feeder = live_computer();
    feeder.write("ready.json", PARTLY_LANDED);
    feeder.write(SETTING, ON);
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    let start = &starts(&feeder)[0];
    assert_eq!(start["items"][0], "plangraph:AAA-2", "{start}");
    assert_eq!(
        start["reason"],
        "started item with a missing part with priority 10"
    );
}

/// Above ten open pull requests, or without a count, only started items are taken.
#[test]
fn many_open_pull_requests_leave_only_started_items() {
    for (gh, only_started) in [
        ("printf '[0,0,0,0,0,0,0,0,0,0]'", false),
        ("printf '[0,0,0,0,0,0,0,0,0,0,0]'", true),
        ("exit 1", true),
    ] {
        let feeder = live_computer();
        feeder.write("ready.json", PARTLY_LANDED);
        let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
        feeder.write(POLICY, format!("open_pr_bound = 10\n{policy}"));
        feeder.script("gh", gh);
        let (_, row) = scheduled(&feeder);
        let taken = &row["would_start"][0]["card"];
        assert_eq!(taken["item_key"], "plangraph:AAA-2", "{gh}: {row}");
        let dropped = row["skipped"].as_array().unwrap().iter().any(|skip| {
            skip["item_key"] == "plangraph:AAA-1"
                && skip["reason"]
                    .as_str()
                    .unwrap()
                    .starts_with("only_started_items")
        });
        assert_eq!(dropped, only_started, "{gh}: {row}");
        assert_eq!(
            row["limits"]["open_pull_requests"]["only_started_items"],
            only_started
        );
    }
}

/// A used-up hourly token budget refuses with its reason; a start row counts its estimate.
#[test]
fn the_hourly_token_budget_refuses_with_its_reason() {
    let feeder = live_computer();
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(POLICY, format!("token_budget_per_hour = 100000\n{policy}"));
    feeder.write(SETTING, ON);
    let booked =
        json!({"at":chrono::Utc::now().timestamp(),"event":"start","estimate_tokens":100000});
    feeder.write(&format!("{STATE}/starts.jsonl"), format!("{booked}\n"));
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["reason"], "token_budget:100000/100000", "{row}");
    assert_eq!(row["limits"]["token_budget_per_hour"], 100000);
    assert_eq!(row["limits"]["tokens_last_hour"], 100000);
}

/// Speed work goes first among equal priorities, and the decision names its category.
#[test]
fn a_decision_names_the_category_and_takes_speed_work_first() {
    let feeder = live_computer();
    feeder.write(
        "ready.json",
        r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":10},{"key":"plangraph:AAA-2","state":"open","priority":10,"note":"category: speed"}]}"#,
    );
    feeder.write(SETTING, ON);
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(row["item_key"], "plangraph:AAA-2", "{row}");
    assert_eq!(row["category"], "speed", "{row}");
}

/// Only the computer the repository policy names may start, whatever its own setting says.
#[test]
fn only_the_live_host_starts() {
    let shipped: toml::Value =
        toml::from_str(include_str!("../../../../deploy/feeder/policy.toml")).unwrap();
    assert_eq!(shipped["live_host"].as_str(), Some("tower-1"));

    let feeder = computer("tower-1", Some("\"tower-1\""));
    feeder.write(SETTING, ON);
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(starts(&feeder)[0]["computer"], "tower-1");

    for host in ["dell-build", "ws-build"] {
        let feeder = computer(host, Some("\"tower-1\""));
        assert_stays_dry(&feeder, "not_the_live_host:tower-1");
        feeder.write(SETTING, ON);
        assert_stays_dry(&feeder, "not_the_live_host:tower-1");
    }
}

/// The name is compared in its canonical form, so an alias of the host registry counts.
#[test]
fn an_alias_of_the_live_host_is_the_live_host() {
    let feeder = computer("coding", Some("\"tower-1\""));
    feeder.write(SETTING, ON);
    feeder.write(
        ".config/plangraph/hosts.json",
        json!({"self":"coding","hosts":[{"id":"coding","aliases":["tower-1"]}]}).to_string(),
    );
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["live"]["held_by"], Value::Null, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
}

/// Without a name no computer starts, and a list of names is no policy.
#[test]
fn without_one_live_host_every_computer_stays_dry() {
    for live_host in [None, Some("\"\""), Some("\" \"")] {
        let feeder = computer("tower-1", live_host);
        feeder.write(SETTING, ON);
        assert_stays_dry(&feeder, "no_live_host");
    }
    let feeder = computer("tower-1", Some("[\"tower-1\", \"dell-build\"]"));
    feeder.write(SETTING, ON);
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["reason"], "invalid policy", "{row}");
    assert_eq!(row["live"]["held_by"], "invalid_policy", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// A policy handed to the command never makes a computer live, not even the shipped path.
#[test]
fn a_policy_given_by_hand_never_starts() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    for policy in ["policy.toml", POLICY] {
        let output = feeder
            .feed_command()
            .args(["--policy", policy, "--record-shadow", "--live-facts"])
            .output()
            .unwrap();
        let row = tick_row(&output);
        assert_eq!(row["dry_run"], true, "{policy}: {row}");
        assert_eq!(row["live"]["held_by"], "policy_given_by_hand", "{row}");
        assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
    }
}

/// The name is read again before the spawn, so taking it away stops a claimed start.
#[test]
fn a_live_host_taken_away_stops_a_claimed_start() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy-on-claim",
        format!("live_host = \"tower-1\"\n{policy}"),
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["reason"], "not_the_live_host:tower-1", "{row}");
    assert!(!feeder.at("spawns").exists());
    assert_eq!(feeder.rows("releases").len(), 2);
    assert!(starts(&feeder).is_empty());
}
