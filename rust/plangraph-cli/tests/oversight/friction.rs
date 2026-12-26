use super::*;

/// A friction finding blocks handoff until the operator records its item.
#[test]
fn friction_handoff_refuses_an_unacknowledged_signature() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/oversight");
    let inbox = root.join("inbox/overseer/open");
    fs::create_dir_all(&inbox).unwrap();
    let id = "F-20261211T060400Z-friction.untracked-123456789abc";
    let row = serde_json::json!({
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
    ] {
        let dir = state.join("runs").join(id);
        fs::create_dir_all(&dir).unwrap();
        let reason = match id {
            "run-3" => "docs map rejected".into(),
            "run-4" => "known timeout".into(),
            _ => format!("whitespace rejected at {sha}"),
        };
        fs::write(
            dir.join("record.json"),
            serde_json::json!({"status": status, "ended": now, "reason": reason}).to_string(),
        )
        .unwrap();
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
        ("gh", "#!/bin/sh\necho '[]'"),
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
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|row| row["check"] == "friction.untracked"));
    assert!(rows
        .iter()
        .any(|row| row["evidence"]["signature"] == "protected ref rejected"));
    let grouped = rows
        .iter()
        .find(|row| row["evidence"]["signature"] == "whitespace rejected at")
        .unwrap();
    assert_eq!(grouped["count"], 2);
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
