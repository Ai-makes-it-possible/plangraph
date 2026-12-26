//! Limits that a live start must not pass: tokens of all projects, writer places and the record.

use super::feeder_safety_support::{tick_row, Feeder, FIXED_FACTS, MARKER, STATE};
use super::live::{live_computer, scheduled, starts, ON, POLICY, SETTING};
use super::live_guard::assert_stopped;
use serde_json::{json, Value};
use std::fs;

const RECORD: &str = ".local/state/plangraph/feeder/starts.jsonl";
const RUNS: &str = ".local/state/plangraph/runs";
pub(super) const HAND_SESSION: &str = ".local/state/routing/launch/sessions/hand.json";
/// Two items of different families, so two batches.
const TWO_BATCHES: &str = r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},{"key":"plangraph:BBB-1","state":"open","priority":10}]}"#;

/// Use a PID that stays alive for the duration of every feeder subprocess in the test.
pub(super) fn hand_writer() -> Value {
    json!({"name":"writer","session_name":"hand","host":"fixture-writer","pid":std::process::id()})
}

/// A live computer whose policy starts with `lines`.
pub(super) fn with_policy(lines: &str) -> Feeder {
    let feeder = live_computer();
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(POLICY, format!("{lines}{policy}"));
    feeder.write(SETTING, ON);
    feeder
}

/// An attempt that used `tokens` and has just ended.
pub(super) fn attempt(tokens: u64) -> String {
    let ended = chrono::Utc::now().to_rfc3339();
    json!([{"role":"implement","host":"fixture-writer","exit_class":"ok","attempt_id":"run-x",
        "started_at":ended,"ended_at":ended,"tokens_in":tokens,"tokens_out":0}])
    .to_string()
}

/// A live computer with two places and two batches to fill them with.
fn two_batches(lines: &str) -> Feeder {
    let feeder = with_policy(lines);
    let policy = fs::read_to_string(feeder.at(POLICY)).unwrap();
    feeder.write(
        POLICY,
        policy.replace("fixture-writer = 1", "fixture-writer = 2"),
    );
    feeder.write("attempts.json", attempt(0));
    feeder.write("ready.json", TWO_BATCHES);
    feeder
}

fn dry(feeder: &Feeder, mode: &str) -> Value {
    let output = feeder
        .command()
        .args(["feed", "--once", "--house-rules", "rules.md"])
        .args(["--live-facts", mode])
        .output()
        .unwrap();
    tick_row(&output)
}

/// A login that sees only its own projects cannot tell the total, so nothing starts.
#[test]
fn a_token_total_of_one_project_is_unknown() {
    for principal in [
        r#"{"name":"fixture","role":"worker","projects":["plangraph"]}"#,
        r#"{"name":"fixture","role":"worker"}"#,
    ] {
        let feeder = with_policy("token_budget_per_hour = 1000000\n");
        feeder.write("whoami.json", principal);
        let (_, row) = scheduled(&feeder);
        let reason = row["reason"].as_str().unwrap();
        assert!(reason.starts_with("token_total_unknown"), "{row}");
        assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
    }
}

/// Without a budget too: the host pause needs the attempts of every project.
#[test]
fn a_scoped_login_starts_nothing_without_a_token_budget_either() {
    let feeder = with_policy("");
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture","role":"worker","projects":["plangraph"]}"#,
    );
    let (_, row) = scheduled(&feeder);
    let reason = row["reason"].as_str().unwrap();
    assert!(reason.starts_with("attempt_history_unknown: "), "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// The start's own estimate does not count against it: the budget still admits one start.
#[test]
fn the_estimate_of_the_start_itself_does_not_stop_it() {
    let feeder = with_policy("token_budget_per_hour = 1000\nestimate_tokens = 1000\n");
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
}

/// The policy cap holds although the local setting allows two writers, and whatever cannot be
/// read about the writers counts as a full computer.
#[test]
fn another_writer_or_an_unreadable_record_stops_before_a_claim() {
    let session = hand_writer().to_string();
    let record = format!("{RUNS}/run-hand/record.json");
    let registered = r#"{"runs":[{"run_id":"run-hand","run_kind":"fleet-session","role":"writer","status":"running","host":"fixture-writer"}]}"#;
    for (path, text, reason) in [
        (HAND_SESSION, session.as_str(), "max_writers"),
        ("runs.json", registered, "max_writers"),
        (HAND_SESSION, "{torn", "writers_unreadable"),
        (record.as_str(), "{torn", "writers_unreadable"),
    ] {
        let feeder = with_policy("");
        // A recent success, so that only the cap holds the second writer.
        feeder.write("attempts.json", attempt(0));
        fs::create_dir_all(feeder.at(path).parent().unwrap()).unwrap();
        feeder.write(path, text);
        let (_, row) = scheduled(&feeder);
        assert_eq!(row["reason"], reason, "{path}: {row}");
        assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
    }
}

/// A record that was unreadable before the tick stops it before any claim.
#[test]
fn an_unreadable_run_record_stops_before_a_claim() {
    let feeder = with_policy("");
    fs::create_dir_all(feeder.at(RUNS).join("run-torn")).unwrap();
    feeder.write(&format!("{RUNS}/run-torn/record.json"), "{torn");
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["reason"], "writers_unreadable", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
    let row = dry(&feeder, "--readback");
    assert_eq!(row["reason"], "writers_unreadable", "{row}");
    assert_eq!(row["error"], true, "{row}");
}

/// While another start holds the place lock of this computer, the feeder does not start.
#[test]
fn a_start_in_progress_elsewhere_stops_the_spawn() {
    let feeder = with_policy("");
    let state = feeder.at(".local/state/plangraph");
    fs::create_dir_all(&state).unwrap();
    let held = pg_worker_core::lockfile::try_lock(&state.join("native-writer-admission.lock"))
        .unwrap()
        .unwrap();
    let (_, row) = scheduled(&feeder);
    drop(held);
    assert_eq!(row["reason"], "writer_admission_busy", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// A spawner that never ran used none of the hour: the next tick starts.
#[test]
fn a_start_stopped_before_the_spawner_is_not_counted() {
    let feeder = with_policy("token_budget_per_hour = 1000\nestimate_tokens = 1000\n");
    let setting = ON.replace("starts_per_hour = 4", "starts_per_hour = 1");
    feeder.write(SETTING, setting);
    feeder.write("on-dispatch", format!(": > \"$HOME/{MARKER}\"\n"));
    let (_, row) = scheduled(&feeder);
    assert_stopped(&feeder, &row, "kill_switch");
    fs::remove_file(feeder.at(MARKER)).unwrap();
    fs::remove_file(feeder.at("on-dispatch")).unwrap();
    fs::remove_file(feeder.at("backoff-writes")).unwrap();
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(row["live"]["starts_last_hour"], 1, "{row}");
}

/// A dry tick and a readback say that the record cannot be read, as the live tick does.
#[test]
fn an_unreadable_start_record_is_an_error_in_every_mode() {
    for mode in ["--readback", "--dry-run"] {
        let feeder = with_policy("");
        feeder.write(RECORD, "{torn");
        let row = dry(&feeder, mode);
        assert_eq!(row["decision"], "refused", "{mode}: {row}");
        assert_eq!(row["reason"], "start_record_unreadable", "{mode}: {row}");
        assert_eq!(row["error"], true, "{mode}: {row}");
    }
}

/// The batch that the hourly limit holds back is named.
#[test]
fn the_batch_the_hour_holds_back_is_named() {
    let feeder = two_batches("");
    feeder.write(
        SETTING,
        ON.replace("starts_per_hour = 4", "starts_per_hour = 1"),
    );
    let row = dry(&feeder, "--readback");
    assert_eq!(row["slots"], 1, "{row}");
    assert_eq!(
        row["first_refused"]["item_keys"],
        json!(["plangraph:BBB-1"]),
        "{row}"
    );
}

/// A tick that started a batch and then failed is an error, not an evaluated tick.
#[test]
fn a_tick_that_fails_after_a_start_is_recorded_as_unavailable() {
    // Only the mechanical tick without a setting starts a second batch.
    let feeder = Feeder::new("fixture-writer");
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy.toml",
        policy.replace("fixture-writer = 1", "fixture-writer = 2"),
    );
    feeder.write("attempts.json", attempt(0));
    feeder.write("ready.json", TWO_BATCHES);
    let output = feeder
        .mechanical_command(&[FIXED_FACTS, &["--record-shadow"]].concat())
        .env(
            "FIXTURE_RECEIPT",
            r#"{"run_id":"run-live","status":"running"}"#,
        )
        .output()
        .unwrap();
    let (exit, row) = (output.status.code().unwrap(), tick_row(&output));
    // The started batch stays reported; the tick itself failed, for the unit and for oversight.
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(row["error"], true, "{row}");
    assert_eq!(row["slots"], 1, "{row}");
    assert_eq!(row["reason"], row["stopped"], "{row}");
    let shadow: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap()).unwrap();
    assert_eq!(shadow[0]["outcome"], "unavailable", "{shadow}");
    assert_eq!(shadow[0]["batches"][0][0], "plangraph:AAA-1", "{shadow}");
}

/// Start rows that age out of the record keep their permission.
#[test]
fn a_permission_outlives_the_record_cap() {
    let feeder = with_policy("");
    let old = |n: usize| {
        json!({"at":1,"event":"start","status_path":format!("/fixture/{n}/status.txt")}).to_string()
            + "\n"
    };
    feeder.write(RECORD, (0..5000).map(old).collect::<String>());
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(starts(&feeder).len(), 5000);
    let kept = fs::read_to_string(feeder.at(STATE).join("permitted-starts.txt")).unwrap();
    assert!(kept.starts_with("/fixture/0/status.txt\n"), "{kept}");
}

/// A short batch of started work passes the public admission that a spawn runs.
#[test]
fn a_batch_of_started_work_passes_the_public_admission() {
    use std::io::Write;
    use std::process::Stdio;

    let feeder = with_policy("open_pr_bound = 0\n");
    feeder.script("gh", "printf '[0]'");
    feeder.script("pg-spawnd", "printf '{\"admitted\":true}'");
    feeder.write(
        "docs/specs/BBB-1.card.yaml",
        r#"{"cards":{"BBB-1":{"write_set":["src/one.rs"]}}}"#,
    );
    let started = |key: &str, priority: u8| {
        let branch = format!("lane/{}", key.to_ascii_lowercase());
        json!({"key":format!("plangraph:{key}"),"state":"open","priority":priority,
            "context":{"work_exists":{"lanes":[branch]}}})
    };
    let ready = json!({"items":[started("AAA-1", 20), started("AAA-2", 10),
        {"key":"plangraph:BBB-1","state":"open","priority":5}]});
    feeder.write("ready.json", ready.to_string());
    for key in ["AAA-1", "AAA-2"] {
        let branch = format!("lane/{}", key.to_ascii_lowercase());
        feeder.write(
            &format!("show-plangraph:{key}"),
            json!({"state":"claimed","epoch":if key == "AAA-1" { 11 } else { 22 },
                "evidence":[],"work_exists":{"lanes":[branch]}})
            .to_string(),
        );
    }
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    let card = fs::read(feeder.at("card-at-spawn")).unwrap();
    let mut child = feeder
        .command()
        .args(["batch", "admit"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&card).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// A failing local writer-list command is named in the scheduled refusal.
#[test]
fn a_failed_local_writer_listing_keeps_its_program_and_exit_status() {
    let feeder = with_policy("");
    feeder.write("on-inventory", "exit 7\n");
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["reason"], "writers_unreadable", "{row}");
    let source = row["unreadable_source"].as_str().unwrap();
    assert!(source.contains("plangraph.spawner.cli ps --local"), "{row}");
    assert!(source.contains("exit status: 7"), "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}
