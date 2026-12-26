//! Owner incident admission through the CLI, Keeper snapshot and protected decision log.
#![cfg(unix)]

#[allow(dead_code)]
mod feeder_safety_support;
#[allow(dead_code)]
#[path = "feeder_safety/grant.rs"]
mod grant;
#[path = "../../test_support/python.rs"]
mod test_python;

use feeder_safety_support::Feeder;
use serde_json::{json, Value};
use std::{io::Write, process::Stdio};

/// A singleton needs its own P10 priority and an active decision row naming its exact key.
#[test]
fn owner_incident_batch_requires_a_matching_decision_and_p10() {
    let feeder = Feeder::new("fixture-writer");
    grant::permit(&feeder, "fixture-writer");
    feeder.script("pg-spawnd", r#"printf '%s\n' '{"admitted":true}'"#);
    grant::publish(
        &feeder,
        &[
            grant::row("D-9", "Start the incident `demo:INCIDENT` alone."),
            grant::row("D-10", "Start the incident `demo:INCIDENT-OTHER` alone."),
            grant::row("D-11", "Start the incident `other:INCIDENT` alone."),
            grant::row(
                "D-12",
                "Withdrawn. Start the incident `demo:INCIDENT` alone.",
            ),
        ]
        .concat(),
    );
    let exception = json!({"reason":"owner_incident","decision_id":"D-9"});
    let cases = [
        (10, "D-9", None),
        (10, "D-8", Some("decision_missing")),
        (10, "D-10", Some("does not name demo:INCIDENT")),
        (10, "D-11", Some("does not name demo:INCIDENT")),
        (10, "D-12", Some("decision_withdrawn")),
        (9, "D-9", Some("requires demo:INCIDENT to be P10")),
    ];
    for args in [
        &["batch", "admit"][..],
        &["batch", "admit", "--record-owner-incident"],
    ] {
        for (priority, decision, refusal) in cases {
            feeder.write(
                "snapshot.json",
                json!({"items":[{"key":"demo:INCIDENT","state":"open","priority":priority,
                                 "effective_priority":10}]})
                .to_string(),
            );
            let mut card = json!({"item_keys":["demo:INCIDENT"],"run_kind":"native-codex",
                                 "batch_exception":exception});
            card["batch_exception"]["decision_id"] = json!(decision);
            let mut child = feeder
                .command()
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            write!(child.stdin.take().unwrap(), "{card}").unwrap();
            let output = child.wait_with_output().unwrap();
            assert_eq!(
                output.status.success(),
                refusal.is_none(),
                "{priority} {decision}: {output:?}"
            );
            if let Some(refusal) = refusal {
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    stderr.starts_with("batch_size:") && stderr.contains(refusal),
                    "{stderr}"
                );
            } else {
                let row: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(row["batch_exception"], exception);
                assert_eq!(row["batch_exception_count"], 1);
            }
        }
    }
}
