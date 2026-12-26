use std::fs;

#[path = "oversight/feeder_shadow.rs"]
mod feeder_shadow;
#[path = "oversight/feeder_shadow_gaps.rs"]
mod feeder_shadow_gaps;
#[path = "support/oversight_cli.rs"]
mod fixture;
#[path = "oversight/roles.rs"]
mod roles;
use fixture::{bus_client, oversight, oversight_command};

/// Exercise repository resolution, the GitHub request, and distinct inbox findings.
#[cfg(unix)]
#[test]
fn ci_variables_records_every_missing_name_in_the_inbox() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    write_private_executable(
        home.path().join("git"),
        "#!/bin/sh\n[ \"$#:$*\" = '3:remote get-url origin' ] || exit 1\necho https://example.test/team/repo.git",
    );
    write_private_executable(
        home.path().join("gh"),
        "#!/bin/sh\n[ \"$#:$*\" = '6:variable list --repo team/repo --json name' ] || exit 1\necho '[]'",
    );
    let run = oversight_command(home.path())
        .env("PATH", home.path())
        .env("PLANGRAPH_HOST_NAME", "fixture")
        .args(["run", "--check", "ci.variables"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let stdout = String::from_utf8(run.stdout).unwrap();
    assert!(stdout.contains("blind=0"), "{stdout}");
    let output = oversight(home.path(), &["inbox", "--role", "overseer", "--json"]);
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(output.lines().last().unwrap()).unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    for name in ["LAND_CREATOR_ID", "CI_SELF_HOSTED", "CI_SELF_HOSTED_WIN"] {
        let key = format!("ci.variables:fixture:{name}");
        let row = rows.iter().find(|row| row["key"] == key).unwrap();
        assert_eq!(row["evidence"]["variable"], name);
    }
}

#[test]
fn custom_dedup_template_controls_the_finding_key() {
    let home = tempfile::tempdir().unwrap();
    let feeder = home.path().join(".local/state/plangraph/feeder");
    fs::create_dir_all(&feeder).unwrap();
    fs::write(
        feeder.join("events.jsonl"),
        include_str!("fixtures/oversight/feeder-error.jsonl"),
    )
    .unwrap();
    let config = home.path().join("checks.toml");
    fs::write(
        &config,
        include_str!("../src/oversight/checks.toml").replace(
            "feeder.error:<host>:<normalized reason>",
            "<check>:custom:<host>:<normalized reason>",
        ),
    )
    .unwrap();
    let run = oversight_command(home.path())
        .env("PLANGRAPH_OVERSIGHT_CHECKS", config)
        .env("PLANGRAPH_HOST_NAME", "fixture")
        .args(["run", "--check", "feeder.error"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let output = oversight(home.path(), &["inbox", "--role", "overseer", "--json"]);
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(output.lines().last().unwrap()).unwrap();
    assert_eq!(
        rows[0]["key"],
        "feeder.error:custom:fixture:keeper unavailable"
    );
}

/// Repeated feeder observations share one inbox entry and acknowledgement clears the action.
#[test]
fn feeder_alarm_is_deduplicated_and_acknowledged() {
    let home = tempfile::tempdir().unwrap();
    let feeder = home.path().join(".local/state/plangraph/feeder");
    fs::create_dir_all(&feeder).unwrap();
    let event = include_str!("fixtures/oversight/feeder-error.jsonl");
    fs::write(feeder.join("events.jsonl"), event).unwrap();
    // A bus that takes no line: the alarm stays the only finding and its line stays due.
    bus_client(home.path(), "#!/bin/sh\nexit 1\n");
    oversight(home.path(), &["run", "--check", "feeder.error"]);
    fs::write(feeder.join("events.jsonl"), event.repeat(2)).unwrap();
    oversight(home.path(), &["run", "--check", "feeder.error"]);
    let actionable = || {
        let output = oversight(home.path(), &["inbox", "--json", "--actionable"]);
        serde_json::from_str::<Vec<serde_json::Value>>(output.lines().last().unwrap()).unwrap()
    };
    let rows = actionable();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["severity"], "URGENT");
    let id = rows[0]["id"].as_str().unwrap();
    oversight(home.path(), &["ack", id, "--item", "plangraph:FIXTURE"]);
    assert!(actionable().is_empty());
    let history = oversight(home.path(), &["inbox", "--json"]);
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(history.lines().last().unwrap()).unwrap();
    assert_eq!(rows[0]["ack"]["item"], "plangraph:FIXTURE");
}

#[test]
fn forced_stale_check_records_the_missing_previous_heartbeat() {
    let home = tempfile::tempdir().unwrap();
    let run = oversight_command(home.path())
        .env("PLANGRAPH_HOST_NAME", " \t ")
        .env("HOSTNAME", "fixture")
        .args(["run", "--check", "oversight.stale"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    let run_log = String::from_utf8(run.stdout).unwrap();
    assert!(
        run_log.starts_with("OVERSIGHT checked=1 blind=0 dropped=0\n"),
        "{run_log}"
    );
    assert!(
        run_log.lines().any(|line| line.starts_with("FINDING new ")
            && line.ends_with("runner heartbeat is missing")),
        "{run_log}"
    );
    let output = oversight(home.path(), &["inbox", "--role", "overseer", "--json"]);
    let (runner, rows) = output.split_once('\n').unwrap();
    assert!(runner.starts_with("RUNNER OK"), "{runner}");
    let rows: Vec<serde_json::Value> = serde_json::from_str(rows).unwrap();
    assert_eq!(rows[0]["check"], "oversight.stale");
    assert_eq!(rows[0]["host"], "fixture");
    assert_eq!(rows[0]["summary"], "runner heartbeat is missing");
}

#[test]
fn error_true_fires_and_escalates_at_two() {
    let home = tempfile::tempdir().unwrap();
    let feeder = home.path().join(".local/state/plangraph/feeder");
    fs::create_dir_all(&feeder).unwrap();
    let events = feeder.join("events.jsonl");
    let error = include_str!("fixtures/oversight/feeder-error.jsonl");
    fs::write(&events, error).unwrap();

    oversight(home.path(), &["run", "--check", "feeder.error"]);
    let inbox = oversight(home.path(), &["inbox", "--role", "overseer"]);
    assert!(
        inbox.contains("WARN") && inbox.contains("feeder.error"),
        "{inbox}"
    );

    fs::write(&events, format!("{error}{error}")).unwrap();
    oversight(home.path(), &["run", "--check", "feeder.error"]);
    let inbox = oversight(home.path(), &["inbox", "--role", "overseer"]);
    assert!(
        inbox.contains("URGENT") && inbox.contains("feeder.error"),
        "{inbox}"
    );
}

#[test]
fn first_run_advances_heartbeat_and_a_seeded_finding_clears() {
    use serde_json::Value;
    use std::io::Write;

    let home = tempfile::tempdir().unwrap();
    let feeder = home.path().join(".local/state/plangraph/feeder");
    fs::create_dir_all(&feeder).unwrap();
    let events = feeder.join("events.jsonl");
    fs::write(
        &events,
        include_str!("fixtures/oversight/feeder-error.jsonl"),
    )
    .unwrap();

    let read = || {
        let output = oversight(home.path(), &["inbox", "--role", "overseer", "--json"]);
        let (runner, body) = output.split_once('\n').unwrap();
        (
            runner.to_owned(),
            serde_json::from_str::<Vec<Value>>(body).unwrap(),
        )
    };
    assert!(read().0.starts_with("RUNNER STALE"));

    let run = || oversight(home.path(), &["run", "--check", "feeder.error"]);
    run();
    let (runner, findings) = read();
    assert!(runner.starts_with("RUNNER OK"));
    let finding = findings
        .iter()
        .find(|row| row["check"] == "feeder.error")
        .unwrap();
    assert_eq!(finding["state"], "open");
    let id = finding["id"].as_str().unwrap();
    oversight(
        home.path(),
        &["ack", id, "--item", "PLAN-FIX", "--lesson", "LE-FEEDER"],
    );

    let mut log = fs::OpenOptions::new().append(true).open(events).unwrap();
    for _ in 0..3 {
        writeln!(log, r#"{{"decision":"idle","dry_run":false}}"#).unwrap();
        run();
    }

    let (runner, findings) = read();
    assert!(runner.starts_with("RUNNER OK"));
    let cleared = findings.iter().find(|row| row["id"] == id).unwrap();
    assert_eq!(cleared["state"], "cleared");
    assert_eq!(cleared["ack"]["lesson"], "LE-FEEDER");
    let fix = "a".repeat(40);
    oversight(home.path(), &["ack", id, "--fix", &fix]);
    assert!(read().1.iter().all(|finding| finding["id"] != id));
}

#[path = "oversight/friction.rs"]
mod friction;

/// The user unit drops only the exact zero-duration Keeper lock diagnostic.
#[test]
fn keeper_unit_omits_only_zero_lock_waits() {
    let unit = include_str!("../../../deploy/systemd/plangraph-keeper.service");
    let filter = unit
        .lines()
        .find_map(|line| line.strip_prefix("LogFilterPatterns=~"))
        .expect("the Keeper unit declares a journal deny pattern");
    let pattern = regex::Regex::new(filter).unwrap();
    assert!(pattern.is_match("keeper: lock_wait phase=auth waiter=whoami wait_ms=0 covered_ms=0"));
    for line in [
        "keeper: lock_wait phase=auth waiter=whoami wait_ms=10 covered_ms=0",
        "keeper: lock_wait phase=auth waiter=whoami wait_ms=20 covered_ms=0",
        "keeper: request_timing phase=auth waiter=whoami wait_ms=0 covered_ms=0",
        "error: keeper: lock_wait phase=auth waiter=whoami wait_ms=0 must be visible",
    ] {
        assert!(!pattern.is_match(line), "{line}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn compiler_cache_check_journals_counters_and_opens_a_finding_for_errors() {
    let home = tempfile::tempdir().unwrap();
    let profile = home.path().join(".config/plangraph");
    let bin = home.path().join(".local/bin");
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        profile.join("plangraph.env"),
        "SCCACHE_DIR=/fixture/cache\n",
    )
    .unwrap();
    pg_worker_core::executable_test_support::write_script(
        &bin,
        "sccache",
        r#"#!/bin/sh
[ "$*" = '--show-stats --stats-format json' ] || exit 4
printf '%s\n' '{"effective_cache_mode":"ReadWrite","stats":{"cache_hits":{"counts":{"Rust":2}},"cache_misses":{"counts":{"Rust":2}},"cache_errors":{"counts":{}},"cache_read_errors":0,"cache_write_errors":1,"cache_timeouts":0}}'
"#,
    );
    let run = oversight(home.path(), &["run", "--check", "cargo.cache"]);
    assert!(
        run.contains("hit_rate=50.0% hits=2 misses=2 errors=1"),
        "{run}"
    );
    let inbox = oversight(home.path(), &["inbox", "--role", "overseer"]);
    assert!(
        inbox.contains("hit_rate=50.0% hits=2 misses=2 errors=1"),
        "{inbox}"
    );
}
