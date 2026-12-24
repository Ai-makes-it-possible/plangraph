//! One count of deployment debt per host, shared by the status ledger and both digests.
use super::Fixture;
use serde_json::{json, Value};
use std::io::Write;
use std::process::Stdio;

fn text(fixture: &Fixture, args: &[&str], stdin: &str) -> String {
    let mut child = fixture
        .command()
        .args(args)
        .current_dir(&fixture.repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn inventory_debt_agrees_with_status_and_daily_digest() {
    let fixture = Fixture::new();
    let ledger: Value =
        serde_json::from_str(&text(&fixture, &["deploy-status", "--json"], "")).unwrap();
    assert_eq!(ledger["rows"][0]["state"], "stale", "{ledger}");

    let daily = || -> Value {
        let report = text(
            &fixture,
            &[
                "landing",
                "report",
                "fleet/plangraph",
                "--day",
                "2026-01-01",
                "--fixture",
            ],
            r#"{"stages":[]}"#,
        );
        serde_json::from_str(&report).unwrap()
    };
    let digests = || {
        [
            fixture.digest(),
            text(&fixture, &["resume-digest", "--role", "w"], ""),
        ]
    };
    for digest in digests() {
        assert!(digest.contains("deploy-not-live 1 (code 1)\n"), "{digest}");
    }
    assert_eq!(daily()["deploy_not_live"], 1);
    assert_eq!(daily()["deploy_not_live_hosts"], json!({"code": 1}));

    // A host without an observation is named, never counted as clean.
    let mut registry: Value =
        serde_json::from_slice(&std::fs::read(&fixture.registry).unwrap()).unwrap();
    let mut silent = registry["hosts"][0].clone();
    silent["id"] = json!("silent");
    silent["aliases"] = json!([]);
    registry["hosts"].as_array_mut().unwrap().push(silent);
    std::fs::write(&fixture.registry, registry.to_string()).unwrap();
    for digest in digests() {
        assert!(
            digest.contains("deploy-not-live unknown (code 1, silent observation missing)\n"),
            "{digest}"
        );
    }
    assert!(daily()["deploy_not_live"].is_null());
    assert_eq!(
        daily()["deploy_not_live_hosts"],
        json!({"code": 1, "silent": "observation missing"})
    );
}

fn line(fixture: &Fixture, expected: &str) {
    for digest in [
        fixture.digest(),
        text(fixture, &["resume-digest", "--role", "w"], ""),
    ] {
        assert!(digest.contains(expected), "{expected}: {digest}");
    }
}

#[test]
fn a_host_without_a_usable_observation_keeps_its_name_and_cause() {
    let fixture = Fixture::new();
    // No ledger directory yet.
    line(
        &fixture,
        "deploy-not-live unknown (code observation missing)\n",
    );

    let mut registry: Value =
        serde_json::from_slice(&std::fs::read(&fixture.registry).unwrap()).unwrap();
    let mut broken = registry["hosts"][0].clone();
    broken["id"] = json!("broken");
    broken["aliases"] = json!([]);
    registry["hosts"].as_array_mut().unwrap().push(broken);
    std::fs::write(&fixture.registry, registry.to_string()).unwrap();
    text(&fixture, &["deploy-status", "--json"], "");
    std::fs::write(fixture.ledger_path().with_file_name("broken.json"), "{").unwrap();
    line(
        &fixture,
        "deploy-not-live unknown (broken ledger unreadable, code 1)\n",
    );

    std::fs::write(fixture.repo.join("deploy/manifest.toml"), "# edited\n").unwrap();
    text(&fixture, &["deploy-status", "--json"], "");
    line(&fixture, "code sample failed: deploy/manifest.toml");
}
