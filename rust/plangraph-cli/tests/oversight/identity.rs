use super::{fs, oversight_command};

#[path = "ack_opening.rs"]
mod ack_opening;

fn fixture_host(id: &str, aliases: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "id":id,"aliases":aliases,"transport":"ssh","os":"linux","state_dir":"/fixture/state",
        "env":{},"session_mb":1,"roles":["implement"],
        "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1},
        "warmup":{"warmup_s":1,"ramp_mb":{"implement":1}},"repos":{}
    })
}

#[test]
fn inbox_runner_reply_preserves_explicit_identity_over_inventory() {
    use pg_worker_core::executable_test_support::write_private_executable;

    let home = tempfile::tempdir().unwrap();
    let collector = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    let collector_config = collector.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&collector_config).unwrap();
    let mut registry = serde_json::json!({"version":1,"self":"fixture-target","hosts":[
        fixture_host("fixture-target", &["fixture-alias"])
    ]});
    pg_worker_core::hosts::HostRegistry::from_json_str(&registry.to_string()).unwrap();
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    registry["self"] = serde_json::json!("fixture-collector");
    registry["hosts"]
        .as_array_mut()
        .unwrap()
        .push(fixture_host("fixture-collector", &[]));
    pg_worker_core::hosts::HostRegistry::from_json_str(&registry.to_string()).unwrap();
    fs::write(collector_config.join("hosts.json"), registry.to_string()).unwrap();
    write_private_executable(
        collector.path().join("ssh"),
        "#!/bin/sh\nexec /bin/cat \"$HOME/fixture-reply\"\n",
    );
    let state = home.path().join(".local/state/plangraph/oversight");
    fs::create_dir_all(&state).unwrap();
    let heartbeat = serde_json::json!({"at":chrono::Utc::now(),"host":"fixture-target",
        "runner_version":"fixture","checks":{}});
    fs::write(state.join("heartbeat.json"), heartbeat.to_string()).unwrap();
    let id = "F-20261211T060400Z-friction.untracked-123456789abc";
    let mut row = serde_json::json!({
        "schema": 1, "id": id, "check": "friction.untracked", "key": "fixture finding",
        "host": "fixture-target", "to": ["overseer"], "severity": "WARN", "state": "open",
        "first_seen": "2026-12-11T06:04:00Z", "last_seen": "2026-12-11T06:04:00Z",
        "count": 1, "reopened": 0, "summary": "fixture alarm", "evidence": {}, "suggest": "",
        "revision": 1
    });
    let local_open = collector
        .path()
        .join(".local/state/plangraph/oversight/inbox/overseer/open");
    fs::create_dir_all(&local_open).unwrap();
    fs::write(local_open.join(format!("{id}.json")), row.to_string()).unwrap();
    row["state"] = serde_json::json!("cleared");
    row["cleared_at"] = serde_json::json!("2026-12-11T06:05:00Z");
    row["revision"] = serde_json::json!(2);
    row["ack"] = serde_json::json!({"by":"overseer","item":"fixture:FIX","at":"2026-12-11T06:05:00Z",
        "fix_commit":"0123456789abcdef0123456789abcdef01234567"});
    let terminal = state.join("inbox/overseer/cleared/2026-12");
    fs::create_dir_all(&terminal).unwrap();
    fs::write(terminal.join(format!("{id}.json")), row.to_string()).unwrap();
    for (explicit, advertised) in [
        (Some("fixture-other"), "fixture-other"),
        (Some("fixture-alias"), "fixture-alias"),
        (Some("fixture-target"), "fixture-target"),
        (None, "fixture-target"),
    ] {
        let mut command = oversight_command(home.path());
        if let Some(name) = explicit {
            command.env("PLANGRAPH_HOST_NAME", name);
        }
        let output = command
            .args(["inbox", "--json", "--reconcile"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.starts_with("RUNNER OK "), "{stdout}");
        assert_eq!(
            stdout.lines().next().unwrap().split_whitespace().nth(2),
            Some(advertised)
        );
        fs::write(collector.path().join("fixture-reply"), stdout).unwrap();
        let output = oversight_command(collector.path())
            .args([
                "inbox",
                "--hosts",
                "all",
                "--json",
                "--open",
                "--actionable",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let conflict = explicit == Some("fixture-other");
        assert_eq!(
            stdout
                .lines()
                .any(|line| line.starts_with("RUNNER OK fixture-target ")),
            !conflict,
            "{stdout}"
        );
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
        assert_eq!(rows.iter().any(|row| row["id"] == id), conflict, "{stdout}");
    }

    let pinned_ack = |name: &str| {
        oversight_command(home.path())
            .env("PLANGRAPH_HOST_NAME", name)
            .args([
                "ack",
                id,
                "--host",
                "fixture-target",
                "--local-only",
                "--opening",
                "0:0",
                "--item",
                "fixture:PINNED",
            ])
            .output()
            .unwrap()
    };
    let rejected = pinned_ack("fixture-other");
    assert_eq!(rejected.status.code(), Some(2), "{rejected:?}");
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("explicit host identity conflicts"));
    let read_terminal = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(terminal.join(format!("{id}.json"))).unwrap())
            .unwrap()
    };
    assert_eq!(read_terminal()["ack"]["item"], "fixture:FIX");
    let accepted = pinned_ack("fixture-alias");
    assert!(accepted.status.success(), "{accepted:?}");
    assert_eq!(read_terminal()["ack"]["item"], "fixture:PINNED");

    fs::remove_file(config.join("hosts.json")).unwrap();
    let reply = super::oversight(home.path(), &["inbox", "--json", "--reconcile"]);
    assert!(reply.starts_with("RUNNER OK fixture-target "), "{reply}");
}

#[test]
fn fleet_inbox_preserves_reopened_alarm_until_verified_resolution() {
    use pg_worker_core::executable_test_support::write_private_executable;
    use serde_json::{json, Value};

    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let registry = json!({"version":1,"self":"fixture-collector","hosts":[
        fixture_host("fixture-collector", &[]),
        fixture_host("fixture-emitter", &[]),
        fixture_host("fixture-mirror", &[])
    ]});
    pg_worker_core::hosts::HostRegistry::from_json_str(&registry.to_string()).unwrap();
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    write_private_executable(
        home.path().join("ssh"),
        "#!/bin/sh\ncase \"$6\" in\n  fixture-emitter|fixture-mirror) exec /bin/cat \"$HOME/$6.reply\" ;;\n  *) exit 1 ;;\nesac\n",
    );

    let id = "F-20261211T060400Z-friction.untracked-123456789abc";
    let terminal = json!({
        "schema": 1, "id": id, "check": "friction.untracked", "key": "fixture finding",
        "host": "fixture-emitter", "to": ["overseer"], "severity": "WARN", "state": "cleared",
        "first_seen": "2026-12-11T06:04:00Z", "last_seen": "2026-12-11T06:04:00Z",
        "cleared_at": "2026-12-11T06:05:00Z", "count": 1, "reopened": 0,
        "summary": "fixture alarm cleared", "evidence": {}, "suggest": "", "revision": 2,
        "ack": {"by": "overseer", "item": "fixture:FIX", "at": "2026-12-11T06:05:00Z",
            "fix_commit": "0123456789abcdef0123456789abcdef01234567"}
    });
    let mut reopened = terminal.clone();
    reopened["state"] = json!("open");
    reopened["cleared_at"] = Value::Null;
    reopened["ack"] = Value::Null;
    reopened["reopened"] = json!(1);
    reopened["last_seen"] = json!("2026-12-11T06:06:00Z");
    reopened["summary"] = json!("fixture alarm reopened");
    reopened["revision"] = json!(3);

    let emitter_reply = home.path().join("fixture-emitter.reply");
    let mirror_reply = home.path().join("fixture-mirror.reply");
    let publish = |file: &std::path::Path, host: &str, row: &Value| {
        fs::write(file, format!("RUNNER OK {host} 0s\n[{row}]\n")).unwrap();
    };
    let fleet = |format: &[&str]| {
        let run = oversight_command(home.path())
            .args(["inbox", "--hosts", "all", "--open", "--actionable"])
            .args(format)
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        String::from_utf8(run.stdout).unwrap()
    };
    publish(&emitter_reply, "fixture-emitter", &terminal);
    assert!(fleet(&[]).contains("RUNNER OK fixture-emitter "));
    fs::remove_file(&emitter_reply).unwrap();
    publish(&mirror_reply, "fixture-mirror", &reopened);

    let verify = |emitter_status: &str, expected: bool| {
        let text = fleet(&[]);
        assert!(text.contains(emitter_status), "{text}");
        assert!(text.contains("RUNNER OK fixture-mirror "), "{text}");
        assert_eq!(text.contains(id), expected, "{text}");
        assert_eq!(text.contains("fixture alarm reopened"), expected, "{text}");
        let json = fleet(&["--json"]);
        let rows: Vec<Value> = serde_json::from_str(json.lines().last().unwrap()).unwrap();
        let alarm = rows.iter().find(|row| row["id"] == id);
        assert_eq!(alarm.is_some(), expected, "{json}");
        if let Some(alarm) = alarm {
            assert_eq!(alarm["revision"], 3);
            assert_eq!(alarm["state"], "open");
        }
    };
    verify("RUNNER STALE fixture-emitter ", true);
    publish(&emitter_reply, "fixture-emitter", &terminal);
    verify("RUNNER OK fixture-emitter ", true);

    let mut older_opening = terminal.clone();
    older_opening["revision"] = json!(u64::MAX);
    publish(&emitter_reply, "fixture-emitter", &older_opening);
    verify("RUNNER OK fixture-emitter ", true);

    let mut older_acknowledgment = older_opening.clone();
    older_acknowledgment["state"] = json!("open");
    older_acknowledgment["cleared_at"] = Value::Null;
    publish(&emitter_reply, "fixture-emitter", &older_acknowledgment);
    verify("RUNNER OK fixture-emitter ", true);

    publish(&emitter_reply, "fixture-emitter", &reopened);
    verify("RUNNER OK fixture-emitter ", true);
    fs::remove_file(&mirror_reply).unwrap();
    fs::remove_file(
        home.path()
            .join(".local/state/plangraph/oversight/collect/overseer/fixture-mirror.json"),
    )
    .unwrap();
    publish(&emitter_reply, "fixture-emitter", &older_opening);
    verify_reopened_without_mirror(&fleet, id);
    let mut stale_reply = older_opening;
    stale_reply["reopened"] = json!(1);
    fs::write(
        &emitter_reply,
        format!("RUNNER STALE fixture-emitter 900s\n[{stale_reply}]\n"),
    )
    .unwrap();
    verify_reopened_without_mirror(&fleet, id);
    fs::remove_file(&emitter_reply).unwrap();
    verify_reopened_without_mirror(&fleet, id);
    publish(&mirror_reply, "fixture-mirror", &reopened);

    let mut resolved = terminal;
    resolved["cleared_at"] = json!("2026-12-11T06:07:00Z");
    resolved["last_seen"] = json!("2026-12-11T06:07:00Z");
    resolved["revision"] = json!(3);
    resolved["reopened"] = reopened["reopened"].clone();
    publish(&emitter_reply, "fixture-emitter", &resolved);
    verify("RUNNER OK fixture-emitter ", true);

    resolved["revision"] = json!(4);
    publish(&emitter_reply, "fixture-emitter", &resolved);
    verify("RUNNER OK fixture-emitter ", false);
    fs::remove_file(&emitter_reply).unwrap();
    verify("RUNNER STALE fixture-emitter ", true);

    let mut acknowledged = reopened;
    acknowledged["ack"] = resolved["ack"].clone();
    acknowledged["revision"] = json!(4);
    publish(&emitter_reply, "fixture-emitter", &acknowledged);
    verify("RUNNER OK fixture-emitter ", false);
    fs::remove_file(emitter_reply).unwrap();
    verify("RUNNER STALE fixture-emitter ", true);

    let local_open = home
        .path()
        .join(".local/state/plangraph/oversight/inbox/overseer/open");
    fs::write(
        local_open.join(format!("{id}.json")),
        acknowledged.to_string(),
    )
    .unwrap();
    verify("RUNNER STALE fixture-emitter ", true);
}

fn verify_reopened_without_mirror(fleet: &impl Fn(&[&str]) -> String, id: &str) {
    let text = fleet(&[]);
    assert!(text.contains("fixture alarm reopened"), "{text}");
    let json = fleet(&["--json"]);
    let rows: Vec<serde_json::Value> = serde_json::from_str(json.lines().last().unwrap()).unwrap();
    assert!(
        rows.iter()
            .any(|row| row["id"] == id && row["reopened"] == 1),
        "{json}"
    );
}

#[test]
fn fleet_inbox_reads_live_alarms_and_terminal_evidence_over_one_mib() {
    use pg_worker_core::executable_test_support::write_private_executable;
    use serde_json::{json, Value};

    let home = tempfile::tempdir().unwrap();
    let collector = home.path();
    let emitter = collector.join("emitter");
    let config = collector.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let registry = json!({"version":1,"self":"fixture-collector","hosts":[
        fixture_host("fixture-collector", &[]), fixture_host("fixture-emitter", &[])
    ]});
    pg_worker_core::hosts::HostRegistry::from_json_str(&registry.to_string()).unwrap();
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    let emitter_config = emitter.join(".config/plangraph");
    fs::create_dir_all(&emitter_config).unwrap();
    fs::write(
        emitter_config.join("hosts.json"),
        json!({
            "version":1,"self":"fixture-emitter","hosts":[fixture_host("fixture-emitter", &[])]
        })
        .to_string(),
    )
    .unwrap();
    write_private_executable(collector.join("ssh"), format!(
        "#!/bin/sh\n[ \"$6\" = fixture-emitter ] || exit 1\nshift 8\nHOME=\"$HOME/emitter\"\nPLANGRAPH_ENV_FILE=\"$HOME/empty.env\"\nexport HOME PLANGRAPH_ENV_FILE\nexec '{}' oversight \"$@\"\n",
        env!("CARGO_BIN_EXE_plangraph")
    ));
    let state = emitter.join(".local/state/plangraph/oversight");
    let archive = state.join("inbox/overseer/cleared/2026-12");
    let open = state.join("inbox/overseer/open");
    let local_open = collector.join(".local/state/plangraph/oversight/inbox/overseer/open");
    for path in [&archive, &open, &local_open] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(state.join("heartbeat.json"), json!({
        "at":chrono::Utc::now(), "host":"fixture-emitter", "runner_version":"fixture", "checks":{}
    }).to_string()).unwrap();
    let mut row = json!({
        "schema":1, "id":"", "check":"friction.untracked", "key":"fixture history",
        "host":"fixture-emitter", "to":["overseer"], "severity":"WARN", "state":"cleared",
        "first_seen":"2026-12-11T06:04:00Z", "last_seen":"2026-12-11T06:04:00Z",
        "cleared_at":"2026-12-11T06:05:00Z", "count":1, "reopened":0, "revision":2,
        "summary":"fixture terminal history", "evidence":{"padding":"x".repeat(3100)}, "suggest":"",
        "ack":{"by":"overseer","item":"fixture:FIX","at":"2026-12-11T06:05:00Z",
            "fix_commit":"0123456789abcdef0123456789abcdef01234567"}
    });
    let mut bytes = 0;
    for number in 0..400 {
        let id = format!("F-fixture-history-{number:04}");
        row["id"] = json!(id);
        let encoded = row.to_string();
        bytes += encoded.len();
        fs::write(archive.join(format!("{id}.json")), encoded).unwrap();
    }
    assert!(bytes > 1024 * 1024, "{bytes}");
    let stale_id = "F-fixture-history-0399";
    row["state"] = json!("open");
    row["cleared_at"] = Value::Null;
    row["ack"] = Value::Null;
    row["revision"] = json!(1);
    fs::write(local_open.join(format!("{stale_id}.json")), row.to_string()).unwrap();
    let live_id = "F-fixture-live";
    row["id"] = json!(live_id);
    row["key"] = json!("fixture live");
    fs::write(open.join(format!("{live_id}.json")), row.to_string()).unwrap();

    for format in [&[][..], &["--json"][..]] {
        let output = oversight_command(collector)
            .args(["inbox", "--hosts", "all", "--open", "--actionable"])
            .args(format)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let listing = String::from_utf8(output.stdout).unwrap();
        assert!(listing.contains("RUNNER OK fixture-emitter "), "{listing}");
        assert!(listing.contains(live_id), "{listing}");
        assert!(!listing.contains(stale_id), "{listing}");
    }
}
