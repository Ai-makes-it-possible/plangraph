use serde_json::{json, Value};
use std::fs;

#[path = "support/oversight_cli.rs"]
mod fixture;

const CHECK: &str = "keeper.fleet-projection";

/// Inspect the inbox after the real evaluator runs against the configured snapshot path.
#[test]
fn projection_outage_deduplicates_recovers_and_keeps_unreadable_distinct() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    fixture::bus_client(root, "#!/bin/sh\nexit 0\n");
    let config = root.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("site.toml"),
        "[paths]\nkeeper_snapshot = '~/fixture.snapshot.json'\n",
    )
    .unwrap();
    let snapshot = root.join("fixture.snapshot.json");
    let run = || fixture::oversight(root, &["run", "--check", CHECK]);
    let inbox = || {
        let out = fixture::oversight(root, &["inbox", "--json", "--role", "overseer"]);
        serde_json::from_str::<Vec<Value>>(out.lines().last().unwrap()).unwrap()
    };
    let healthy = json!({"generated":"2026-01-01T00:00:00Z","items":[]});
    fs::write(&snapshot, healthy.to_string()).unwrap();
    assert!(run().contains("blind=0"));
    assert!(inbox().is_empty());

    for second in [1, 2, 3] {
        let generated = format!("2026-01-01T00:00:0{second}Z");
        let description = if second == 1 {
            "a".repeat(9 * 1024 * 1024)
        } else {
            String::new()
        };
        fs::write(
            &snapshot,
            json!({
                "generated": generated,
                "items": [{"description": description}],
                "fleet_error": "projection_failed"
            })
            .to_string(),
        )
        .unwrap();
        assert!(run().contains("blind=0"));
        let rows = inbox();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["check"], CHECK);
        assert_eq!(rows[0]["evidence"]["generated"], generated);
        assert_eq!(rows[0]["evidence"]["snapshot"], "fixture.snapshot.json");
    }

    for unreadable in ["{", "{}"] {
        fs::write(&snapshot, unreadable).unwrap();
        assert!(run().contains("blind=1"));
        let rows = inbox();
        assert!(rows
            .iter()
            .any(|row| row["check"] == CHECK && row["state"] != "cleared"));
        assert!(rows.iter().any(|row| row["check"] == "oversight.blind"
            && row["summary"].as_str().unwrap().contains("unreadable")));
    }

    fs::write(&snapshot, healthy.to_string()).unwrap();
    assert!(run().contains("blind=0"));
    let rows = inbox();
    assert!(
        rows.iter()
            .any(|row| row["check"] == CHECK && row["state"] == "cleared"),
        "{rows:?}"
    );
}
