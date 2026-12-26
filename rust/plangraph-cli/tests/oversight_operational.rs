#![cfg(unix)]
#[path = "support/oversight_cli.rs"]
mod fixture;
use fixture::{bus_client, oversight, oversight_command};
use pg_worker_core::executable_test_support::write_private_executable;
use std::fs;

/// The feeder's backlog query can read the landing command as a single JSON number.
#[test]
fn land_waiting_count_reports_an_empty_acceptance_inventory() {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join(".local/state/plangraph/runs")).unwrap();
    write_private_executable(
        home.path().join("git"),
        "#!/bin/sh\ncase \"$*\" in *'remote get-url origin') echo https://example.test/team/repo.git ;; *'--git-common-dir') echo \"$PWD/.git\" ;; *) exit 1 ;; esac\n",
    );
    write_private_executable(
        home.path().join("gh"),
        "#!/bin/sh\ncase \"$*\" in *repos/team/repo/pulls?state=open*) echo '[]' ;; *) exit 1 ;; esac\n",
    );
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(home.path())
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", home.path())
        .args(["land-train", "waiting", "--repo"])
        .arg(home.path())
        .args(["--format", "count"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(serde_json::from_slice::<u64>(&run.stdout).unwrap(), 0);
}

/// A due run observes the native run records and keeps one alert per cause in each role inbox.
#[test]
fn due_operational_writer_alarms_route_to_attended_and_routing() {
    let home = tempfile::tempdir().unwrap();
    bus_client(
        home.path(),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/deliveries\"\necho 'sent 1f seq=1'\n",
    );
    let state = home.path().join(".local/state/plangraph");
    let now = chrono::Utc::now().timestamp();
    for number in 1..=3 {
        let id = format!("run-fixture-{number}");
        let path = state.join("runs").join(&id);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("record.json"),
            serde_json::json!({
                "run_id":id,"role":"implement","run_kind":"native-codex","status":"failed",
                "ended":now,"reason":"disk_low: fixture","writer_turns":[{}]
            })
            .to_string(),
        )
        .unwrap();
    }
    let path = state.join("runs/run-fixture-review");
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("record.json"),
        serde_json::json!({
            "run_id":"run-fixture-review","role":"review","status":"waiting",
            "started":now-7200,"expected_end":now-3600
        })
        .to_string(),
    )
    .unwrap();
    let config = home.path().join("operational.toml");
    let shipped = include_str!("../src/oversight/checks.toml");
    let valid = shipped
        .split("[[check]]")
        .filter(|row| {
            row.contains("id = \"writer.early-end\"") || row.contains("id = \"writer.review-hold\"")
        })
        .map(|row| format!("[[check]]{row}"))
        .collect::<String>();
    fs::write(&config, valid).unwrap();
    for _ in 0..2 {
        let run = oversight_command(home.path())
            .env("PLANGRAPH_OVERSIGHT_CHECKS", &config)
            .env("PG_HOST_ROLES", "worker")
            .args(["run", "--due"])
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
    }
    let deliveries = fs::read_to_string(home.path().join("deliveries")).unwrap();
    // One message for each role and run holds its lines, and a receipt leaves none to send again.
    assert_eq!(deliveries.lines().count(), 2, "{deliveries}");
    for role in ["attended-impl", "routing"] {
        let to = format!("send {role} URGENT 2 lines waiting; ");
        let message = deliveries.lines().find(|line| line.starts_with(&to));
        let message = message.unwrap_or_else(|| panic!("{role}: {deliveries}"));
        for named in ["writer.early-end", "writer.review-hold"] {
            assert!(message.contains(named), "{message}");
        }
        let output = oversight(home.path(), &["inbox", "--role", role, "--json"]);
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(output.lines().last().unwrap()).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().any(|row| row["check"] == "writer.early-end"
            && row["evidence"]["runs"]
                .as_array()
                .is_some_and(|ids| ids.len() == 3)));
        assert!(rows.iter().any(|row| row["check"] == "writer.review-hold"
            && row["evidence"]["run"] == "run-fixture-review"));
    }
}

/// The observer inspects the configured landing repository even from a fork checkout.
#[test]
fn train_provenance_uses_the_landing_repository() {
    let home = tempfile::tempdir().unwrap();
    write_private_executable(
        home.path().join("git"),
        "#!/bin/sh\ncase \"$*\" in *'remote get-url origin') echo https://example.test/fork/repo.git ;; *) printf '%s\\n' \"$PWD\" ;; esac",
    );
    write_private_executable(
        home.path().join("gh"),
        r#"#!/bin/sh
case "$*" in
  *repos/team/repo/pulls?state=open*) echo '[{"number":71,"base":{"ref":"main"},"head":{"ref":"beta","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","repo":{"full_name":"team/repo"}}}]' ;;
  *repos/team/repo/pulls?state=closed*) echo '[]' ;;
  *) exit 1 ;;
esac"#,
    );
    let output = oversight_command(home.path())
        .env("PG_REPO", home.path())
        .env("PATH", home.path())
        .env("PLANGRAPH_THROUGHPUT_REPO", "team/repo")
        .args(["run", "--check", "landing.train-provenance"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let output = oversight(home.path(), &["inbox", "--role", "attended-impl", "--json"]);
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(output.lines().last().unwrap()).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["evidence"]["pr"], 71);
}
