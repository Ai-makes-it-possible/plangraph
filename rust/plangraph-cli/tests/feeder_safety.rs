#![cfg(target_os = "linux")]

#[path = "feeder_safety/deadline.rs"]
mod deadline;
mod feeder_safety_support;
#[path = "feeder_safety/grant.rs"]
mod grant;
#[path = "feeder_safety/live.rs"]
mod live;
#[path = "feeder_safety/live_findings.rs"]
mod live_findings;
#[path = "feeder_safety/live_gate.rs"]
mod live_gate;
#[path = "feeder_safety/live_grant.rs"]
mod live_grant;
#[path = "feeder_safety/live_guard.rs"]
mod live_guard;
#[path = "feeder_safety/live_host.rs"]
mod live_host;
#[path = "feeder_safety/placement.rs"]
mod placement;
#[path = "feeder_safety/records.rs"]
mod records;
#[path = "../../test_support/python.rs"]
mod test_python;

use feeder_safety_support::{
    mechanical_args, tick_row, Feeder, CONFIG, FIXED_FACTS, JOURNAL, MARKER, RECEIPT, STATE,
};
use serde_json::{json, Value};
use std::{fs, io::ErrorKind, os::unix::fs::symlink, process::Command};

const REVIEWS: &str = ".local/share/plangraph/handoffs/plan-order/reviews";

/// Placement reporting reads the normal journal and counts the actual execution host.
#[test]
fn placement_report_reads_the_existing_feeder_journal() {
    let feeder = Feeder::new("fixture-local");
    let start = json!({"decision":"spawned","run":{"run_id":"run-fixture","placement_host":"fixture-winner"},
        "placement":{"winner":"fixture-winner","candidates":{"fixture-winner":{"rank":1}}}});
    let event =
        json!({"at":chrono::Utc::now().to_rfc3339(),"host":"fixture-local","started":[start]});
    let bytes = format!("{{torn\n{event}\n{{}}\n");
    feeder.write(JOURNAL, &bytes);
    let output = feeder
        .command()
        .args(["feed", "placement-report", "--hours", "24"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let row = tick_row(&output);
    assert_eq!(row["hosts"]["fixture-winner"]["count"], 1);
    assert_eq!(row["skipped_lines"], 2);
    assert_eq!(
        row["hosts"]["fixture-winner"]["starts"][0]["placement"],
        start["placement"]
    );
    assert_eq!(fs::read_to_string(feeder.at(JOURNAL)).unwrap(), bytes);
    assert!(!feeder.at("claims").exists());
}

/// A scheduled source failure gets an unavailable observation, and a computer without a live
/// setting cannot launch.
#[test]
fn a_scheduled_policy_failure_is_recorded_without_mutation() {
    let feeder = live::live_computer();
    feeder.write(MARKER, "");
    feeder.write("malformed.toml", "[");
    let (exit, row) = feeder.feed(
        "",
        &[
            "--dry-run",
            "--record-shadow",
            "--live-facts",
            "--policy",
            "malformed.toml",
        ],
    );
    assert_eq!(exit, 2, "{row}");
    let saved = feeder.at(STATE).join("shadow.json");
    let shadow: Value = serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap();
    assert_eq!(shadow[0]["outcome"], "unavailable");
    assert_eq!(shadow[0]["reason_code"], "policy_invalid");

    fs::remove_file(feeder.at(MARKER)).unwrap();
    let out = feeder
        .command()
        .args([
            "feed",
            "--once",
            "--house-rules",
            "rules.md",
            "--live-facts",
        ])
        .output()
        .unwrap();
    let row = tick_row(&out);
    assert!(out.status.success(), "{row}");
    assert_eq!(row["dry_run"], true, "{row}");
    assert_eq!(row["live"]["held_by"], "no_setting", "{row}");
    let recorded: Value = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
    assert_eq!(recorded[0], shadow[0]);
    assert_eq!(recorded.as_array().unwrap().len(), 2, "{recorded}");
    for file in ["claims", "releases", "spawns", REVIEWS] {
        assert!(!feeder.at(file).exists(), "{file}");
    }
}

/// The installed shadow path evaluates the hold without modifying writer state.
#[test]
fn dry_tick_records_would_spawn_under_the_hold() {
    let feeder = Feeder::new("fixture-writer");
    feeder.write(MARKER, "");
    let args = [FIXED_FACTS, &["--dry-run", "--record-shadow"]].concat();
    let (exit, row) = feeder.feed("", &args);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "would_spawn");
    assert_eq!(row["host"], "fixture-writer");
    assert_eq!(row["reason"], "eligible");
    assert_eq!(row["kill_switch_ignored"], true);
    assert!(row["item_key"].is_string());
    let saved: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap()).unwrap();
    assert_eq!(saved[0]["batches"][0][0], row["item_key"]);
    for file in ["claims", "releases", "spawns", REVIEWS] {
        assert!(!feeder.at(file).exists(), "{file}");
    }
}

/// A registered orchestration-only host exits before it needs Keeper or capacity.
#[test]
fn controller_role_excludes_the_host_before_probing() {
    let feeder = Feeder::new("fixture-controller");
    feeder.write(
        ".config/plangraph/hosts.json",
        r#"{"self":"fixture-controller","hosts":[{"id":"fixture-controller","roles":["orchestrate"]}]}"#,
    );
    fs::remove_file(feeder.at("ready.json")).unwrap();
    let (exit, row) = feeder.feed("", &["--dry-run", "--live-facts"]);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["reason"], "non_writer_host");
    assert_eq!(row["refusals"], json!([]));
    assert!(row["capacity"].is_null());
}

fn assert_policy_error_host(env_host: Option<&str>, registry: Option<&str>, expected: &str) {
    let home = tempfile::tempdir().unwrap();
    if let Some(registry) = registry {
        fs::create_dir_all(home.path().join(CONFIG)).unwrap();
        fs::write(home.path().join(CONFIG).join("hosts.json"), registry).unwrap();
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .env_clear()
        .env("HOME", home.path())
        .current_dir(home.path());
    mechanical_args(&mut command, &["--once", "--policy", "missing.toml"]);
    if let Some(host) = env_host {
        command.env("PLANGRAPH_HOST_NAME", host);
    }
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let row = tick_row(&output);
    assert_eq!(row["decision"], "refused", "{row}");
    assert_eq!(row["error"], true, "{row}");
    assert_eq!(row["reason"], "policy unreadable", "{row}");
    assert_eq!(row["finding"], "no_progress", "{row}");
    assert_eq!(row["host"], expected, "{row}");
    assert_eq!(
        fs::read_to_string(home.path().join(JOURNAL)).unwrap(),
        format!("{row}\n")
    );
}

#[test]
fn policy_error_journals_host_and_no_progress() {
    assert_policy_error_host(Some("fixture-env"), None, "fixture-env");
    assert_policy_error_host(None, None, "unknown");
}

#[test]
fn policy_error_ignores_blank_env_host() {
    for blank in ["", " \t "] {
        assert_policy_error_host(Some(blank), None, "unknown");
    }
}

#[test]
fn policy_error_uses_registry_self_when_env_has_no_host() {
    let registry = Some(r#"{"self":"fixture-registry","hosts":[]}"#);
    assert_policy_error_host(None, registry, "fixture-registry");
    assert_policy_error_host(Some(" \t "), registry, "fixture-registry");
    assert_policy_error_host(Some("fixture-env"), registry, "fixture-env");
    assert_policy_error_host(None, Some(r#"{"self":" ","hosts":[]}"#), "unknown");
    assert_policy_error_host(None, Some("invalid JSON"), "unknown");
}

#[test]
fn blank_env_host_uses_registry_self_for_fixed_and_live_facts() {
    for options in [FIXED_FACTS, &["--live-facts"]] {
        let feeder = Feeder::new("fixture-registry");
        feeder.write(
            ".config/plangraph/hosts.json",
            r#"{"self":"fixture-registry","hosts":[]}"#,
        );
        feeder.write("ready.json", r#"{"items":[]}"#);
        let output = feeder
            .mechanical_command(options)
            .env("PLANGRAPH_HOST_NAME", " \t ")
            .output()
            .unwrap();
        let row = tick_row(&output);
        assert!(output.status.success(), "{options:?}: {row}");
        assert_eq!(row["decision"], "idle", "{row}");
        assert_eq!(row["host"], "fixture-registry", "{row}");
        assert_eq!(feeder.rows(JOURNAL), [row]);
    }
}

#[test]
fn blank_fact_host_is_recorded_as_unknown() {
    let feeder = Feeder::new("fixture-registry");
    feeder.write("ready.json", r#"{"items":[]}"#);
    let mut facts: Value =
        serde_json::from_slice(&fs::read(feeder.at("facts.json")).unwrap()).unwrap();
    facts["host"] = json!(" \t ");
    feeder.write("facts.json", facts.to_string());
    let output = feeder
        .mechanical_command(FIXED_FACTS)
        .env_remove("PLANGRAPH_HOST_NAME")
        .output()
        .unwrap();
    let row = tick_row(&output);
    assert_eq!(row["host"], "unknown", "{row}");
    assert_eq!(feeder.rows(JOURNAL), [row]);
}

#[test]
fn pending_receipt_is_unchanged_while_marker_is_present_or_unreadable() {
    for marker in ["file", "dangling link", "stat error"] {
        let f = Feeder::new("atlas");
        match marker {
            "file" => f.write(MARKER, ""),
            "dangling link" => symlink("fixture-target", f.at(MARKER)).unwrap(),
            "stat error" => {
                fs::remove_dir(f.at(CONFIG)).unwrap();
                symlink("plangraph", f.at(CONFIG)).unwrap();
                assert_ne!(
                    fs::symlink_metadata(f.at(MARKER)).unwrap_err().kind(),
                    ErrorKind::NotFound
                );
            }
            _ => unreachable!(),
        }
        let original = f.seed_terminal_no_commit();

        let (exit, held) = f.feed("", &["--live-facts"]);
        assert!(
            f.at(RECEIPT).is_file(),
            "{marker}: terminal receipt was pruned; event={held}"
        );
        assert_eq!(exit, 0, "{held}");
        assert_eq!(held["decision"], "refused");
        assert_eq!(held["reason"], "kill_switch");
        assert_eq!(held["refusals"], json!(["kill_switch"]));
        assert_eq!(held["dry_run"], false);
        assert_eq!(f.rows(JOURNAL).as_slice(), std::slice::from_ref(&held));

        let (exit, preview) = f.feed("", &["--live-facts", "--readback"]);
        assert_eq!(exit, 0, "{preview}");
        // With an unreadable config directory the host registry is unreadable too, so the
        // preview refuses like a live tick would.
        let expected = if marker == "stat error" {
            "refused"
        } else {
            "would_spawn"
        };
        assert_eq!(preview["decision"], expected, "{marker}: {preview}");
        if marker == "stat error" {
            let error = fs::read(f.at(CONFIG).join("hosts.json")).unwrap_err();
            assert_eq!(preview["reason"], error.to_string(), "{preview}");
        }
        assert_eq!(preview["kill_switch_ignored"], true);
        assert_eq!(preview["dry_run"], true);
        assert_eq!(f.rows(JOURNAL), [held]);
        assert_eq!(fs::read_to_string(f.at(RECEIPT)).unwrap(), original);
        assert_eq!(fs::read_to_string(f.at("held-41")).unwrap(), "41\n");
        for file in ["claims", "releases", "spawns", REVIEWS] {
            assert!(!f.at(file).exists(), "unexpected held tick effect: {file}");
        }

        if marker == "stat error" {
            fs::remove_file(f.at(CONFIG)).unwrap();
            fs::create_dir(f.at(CONFIG)).unwrap();
        } else {
            fs::remove_file(f.at(MARKER)).unwrap();
        }
        let (_, open) = f.feed(r#"{"status":"queued","run_id":"run-next"}"#, FIXED_FACTS);
        assert_eq!(open["decision"], "pending");
        assert!(!f.at(RECEIPT).exists());
        assert!(!f.at("held-41").exists());
        assert_eq!(
            f.rows("releases"),
            [json!({"key":"plangraph:OLD-1","epoch":41})]
        );
    }
}

#[test]
fn a_matching_spawner_listing_recovers_an_unreadable_launch_receipt() {
    let f = Feeder::new("atlas");
    f.write("list-after-spawn", "");
    let (exit, row) = f.feed("truncated receipt", FIXED_FACTS);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
    assert!(!f.at("releases").exists());
    let path = fs::read_dir(f.at(STATE))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path().join("receipt.json"))
        .find(|path| path.is_file())
        .expect("the adopted run must retain its claim association");
    let receipt: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(receipt["run_id"], "run-recovered");
    assert_eq!(
        receipt["claim_epochs"],
        json!({"plangraph:AAA-1":11,"plangraph:AAA-2":22})
    );
}

#[test]
fn spawn_release_requires_definitive_outcome_and_uses_owned_batch_epochs() {
    for (receipt, definitive) in [
        (
            r#"{"status":"refused","run_id":"run-refused","exit_code":2}"#,
            true,
        ),
        (
            r#"{"status":"failed","run_id":"run-failed","ended":2.0,"exit_code":2}"#,
            true,
        ),
        (
            r#"{"status":"cancelled","run_id":"run-cancelled","ended":2.0,"exit_code":2}"#,
            true,
        ),
        (
            r#"{"status":"failed","run_id":"run-survivors","reason":"kill_incomplete","survivors":[42]}"#,
            false,
        ),
        (
            r#"{"status":"failed","run_id":"run-unsettled","exit_code":2}"#,
            false,
        ),
        (r#"{"status":"unknown"}"#, false),
        ("truncated receipt", false),
    ] {
        let f = Feeder::new("atlas");
        let (exit, row) = f.feed(receipt, FIXED_FACTS);
        assert_eq!(exit, 2, "{row}");
        assert_eq!(row["decision"], "refused");
        assert_eq!(row["error"], true);
        assert_eq!(f.rows(JOURNAL).as_slice(), std::slice::from_ref(&row));
        assert_eq!(fs::read_to_string(f.at("spawns")).unwrap(), "spawn\n");
        assert_eq!(
            f.rows("claims"),
            [
                json!({"key":"plangraph:AAA-1"}),
                json!({"key":"plangraph:AAA-2"})
            ]
        );
        let reason = row["reason"].as_str().unwrap();
        if definitive {
            assert!(reason.starts_with("spawn failed; claim released:"), "{row}");
            assert_eq!(
                f.rows("releases"),
                [
                    json!({"key":"plangraph:AAA-1","epoch":11}),
                    json!({"key":"plangraph:AAA-2","epoch":22})
                ],
            );
        } else {
            assert!(
                reason.starts_with("spawn outcome uncertain; claims retained:"),
                "{row}"
            );
            assert!(!f.at("releases").exists());
        }
        for epoch in [11, 22] {
            assert_eq!(f.at(&format!("held-{epoch}")).exists(), !definitive);
        }
        assert_eq!(fs::read_to_string(f.at("held-other")).unwrap(), "99\n");
        assert_eq!(fs::read_dir(f.at(REVIEWS)).unwrap().count(), 1);
        assert!(fs::read_dir(f.at(STATE)).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("launch-")));
    }
}
