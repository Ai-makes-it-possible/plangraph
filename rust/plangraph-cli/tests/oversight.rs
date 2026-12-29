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
        "#!/bin/sh\n[ \"$#:$*\" = '6:variable list --repo team/repo --json name,value' ] || exit 1\necho '[]'",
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
    assert_eq!(run.stdout, b"OVERSIGHT checked=1 blind=0 dropped=0\n");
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

/// A friction finding blocks handoff until the operator records its item.
#[test]
fn friction_handoff_refuses_an_unacknowledged_signature() {
    use serde_json::{json, Value};

    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/oversight");
    let inbox = root.join("inbox/overseer/open");
    fs::create_dir_all(&inbox).unwrap();
    let id = "F-20261211T060400Z-friction.untracked-123456789abc";
    let mut row = json!({
        "schema": 1, "id": id, "check": "friction.untracked", "key": "friction test",
        "host": "fixture", "to": ["overseer"], "severity": "WARN", "state": "open",
        "first_seen": "2026-12-11T06:04:00Z", "last_seen": "2026-12-11T06:04:00Z",
        "count": 2, "reopened": 0, "summary": "whitespace rejected (2 in 24h)",
        "evidence": {}, "suggest": ""
    });
    fs::write(inbox.join(format!("{id}.json")), row.to_string()).unwrap();
    let command = || {
        oversight_command(home.path())
            .args(["handoff-check"])
            .output()
            .unwrap()
    };
    let refused = command();
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(String::from_utf8_lossy(&refused.stdout).contains(id));
    for (sources, warns) in [
        (json!([{"session_id": "other"}]), true),
        (json!([{"role": "review"}]), true),
        (json!([{"session_id": "outgoing", "role": "review"}]), false),
        (json!([{"session_id": "other", "role": "routing"}]), false),
        (json!([{"session_id": "other"}, {}]), false),
        (json!([{"role": ""}]), false),
        (json!([]), false),
        (Value::Null, false),
    ] {
        row["evidence"] = json!({"sources": sources});
        fs::write(inbox.join(format!("{id}.json")), row.to_string()).unwrap();
        let scoped = oversight_command(home.path())
            .arg("handoff-check")
            .args(["--session", "outgoing", "--role", "routing"])
            .output()
            .unwrap();
        assert_eq!(scoped.status.success(), warns, "{sources}: {scoped:?}");
        let output = if warns { scoped.stderr } else { scoped.stdout };
        assert!(String::from_utf8_lossy(&output).contains(id), "{sources}");
        assert_eq!(command().status.code(), Some(2), "{sources}");
    }
    oversight(home.path(), &["ack", id, "--item", "plangraph:FIX-A"]);
    let accepted = command();
    assert!(accepted.status.success(), "{accepted:?}");
}

/// The timed evaluator collapses SHA changes and suppresses an open item's signature.
#[cfg(unix)]
#[test]
fn friction_groups_run_records_and_honors_open_keeper_links() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/plangraph");
    let bin = home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let checkout = home.path().join("checkout");
    fs::create_dir_all(checkout.join("lessons")).unwrap();
    let lesson = serde_json::json!({
        "key": "plangraph:LE-KNOWN", "title": "Known failure", "symptom": "Timeout",
        "cause": "Fixture", "fix": "Acknowledged", "enforced_by": null,
        "keeper_state": "closed", "class": "FIX", "merged_into": null,
        "first_seen": null, "recurrences": 1,
        "notes": ["2026-12-11: Friction-Signature: known timeout"]
    });
    fs::write(
        checkout.join("lessons/catalogue.jsonl"),
        format!("{lesson}\n"),
    )
    .unwrap();
    let now = chrono::Utc::now().timestamp();
    for (id, status, sha) in [
        ("run-1", "failed", "a".repeat(40)),
        ("run-2", "failed", "b".repeat(40)),
        ("run-3", "refused", "c".repeat(40)),
        ("run-4", "refused", "d".repeat(40)),
        ("run-5", "failed", "e".repeat(40)),
    ] {
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        let reason = match id {
            "run-3" => "docs map rejected".into(),
            "run-4" => "known timeout".into(),
            "run-5" => "fixture writer timed out".into(),
            _ => format!("whitespace rejected at {sha}"),
        };
        let mut row = serde_json::json!({"status": status, "ended": now, "reason": reason});
        if matches!(id, "run-1" | "run-5") {
            row["role"] = "implement".into();
        }
        fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    let stamp = chrono::DateTime::from_timestamp(now, 0)
        .unwrap()
        .to_rfc3339();
    fs::write(
        state.join("pre-push-refusals.jsonl"),
        format!(
            "{}\n",
            serde_json::json!({"at":stamp,"reason":"protected ref rejected"})
        ),
    )
    .unwrap();
    for (name, script) in [
        (
            "git",
            "#!/bin/sh\ncase $1 in remote) echo https://example.test/team/repo.git;; rev-parse) echo \"$FIXTURE_CHECKOUT\";; *) exit 1;; esac",
        ),
        ("gh", "#!/bin/sh\ncase $3 in */pulls*) echo \"$FIXTURE_PULLS\";; *) echo \"$FIXTURE_CHECKS\";; esac"),
        (
            "systemctl",
            "#!/bin/sh\necho 'fixture.service loaded failed failed Fixture'",
        ),
        (
            "curl",
            "#!/bin/sh\nprintf '%s\\n200\\n' '{\"items\":[{\"key\":\"plangraph:FIX-A\",\"description\":\"Friction-Signature: docs map rejected\"}]}'",
        ),
    ] {
        write_private_executable(bin.join(name), script);
    }
    let token_file = home.path().join("fixture-token");
    fs::write(&token_file, "fixture").unwrap();
    let run = || {
        oversight_command(home.path())
            .env("PATH", &bin)
            .env("FIXTURE_CHECKOUT", &checkout)
            .env(
                "FIXTURE_PULLS",
                r#"[{"number":1,"base":{"ref":"main"},"head":{"sha":"fixture"}}]"#,
            )
            .env(
                "FIXTURE_CHECKS",
                serde_json::json!({"check_runs":[{
                    "id":1, "head_sha":"fixture", "conclusion":"failure", "completed_at":stamp,
                    "name":"fixture tests"
                }]})
                .to_string(),
            )
            .env("PG_URL", "http://example.test")
            .env("PG_TOKEN_FILE", &token_file)
            .args(["run", "--check", "friction.untracked"])
            .output()
            .unwrap()
    };
    let output = run();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("blind=0"));
    let output = oversight(home.path(), &["inbox", "--json"]);
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(output.lines().last().unwrap()).unwrap();
    assert_eq!(rows.len(), 5, "{rows:?}");
    assert!(rows.iter().all(|row| row["check"] == "friction.untracked"));
    assert!(rows
        .iter()
        .any(|row| row["evidence"]["signature"] == "protected ref rejected"));
    let grouped = rows
        .iter()
        .find(|row| row["evidence"]["signature"] == "whitespace rejected at")
        .unwrap();
    assert_eq!(grouped["count"], 2);
    let ready = oversight_command(home.path())
        .args([
            "handoff-check",
            "--session",
            "outgoing",
            "--role",
            "routing",
        ])
        .output()
        .unwrap();
    assert_eq!(ready.status.code(), Some(2));
    let blocked = String::from_utf8(ready.stdout).unwrap();
    for reason in [
        "whitespace rejected",
        "protected ref rejected",
        "ci job fixture tests failed",
    ] {
        assert!(blocked.contains(reason), "{blocked}");
    }
    let warnings = String::from_utf8_lossy(&ready.stderr);
    assert!(
        warnings.contains("warning:") && warnings.contains("fixture writer timed out"),
        "{warnings}"
    );
    assert!(rows
        .iter()
        .any(|row| row["evidence"]["signature"] == "failed systemd unit fixture.service"));
    fs::write(bin.join("curl"), "#!/bin/sh\nexit 1").unwrap();
    fs::write(
        bin.join("systemctl"),
        "#!/bin/sh\necho 'new-fixture.service loaded failed failed Fixture'",
    )
    .unwrap();
    let output = run();
    assert!(String::from_utf8_lossy(&output.stdout).contains("blind=1"));
    let inbox = oversight(home.path(), &["inbox", "--json"]);
    assert!(inbox.contains("new-fixture.service"), "{inbox}");
    assert!(inbox.contains("link status unknown"), "{inbox}");
    assert!(inbox.contains("keeper"), "{inbox}");
    assert!(
        !inbox.contains("\"signature\":\"known timeout\""),
        "{inbox}"
    );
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
