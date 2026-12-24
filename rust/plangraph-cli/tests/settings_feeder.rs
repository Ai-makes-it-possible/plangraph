//! `settings.json` over what the scheduled feeder records, read from a real tick.
#![cfg(target_os = "linux")]

#[allow(dead_code)]
mod feeder_safety_support;

use feeder_safety_support::{Feeder, FIXED_FACTS};
use serde_json::Value;
use std::fs;

const HOST: &str = "fixture-writer";
const LIST: &str = include_str!("../../../configuration/settings-page.toml");

/// The export of the computer that ran the tick, over the policy the tick read.
fn export(feeder: &Feeder) -> Value {
    for folder in ["tree/configuration", "tree/deploy/feeder"] {
        fs::create_dir_all(feeder.at(folder)).unwrap();
    }
    feeder.write("tree/configuration/settings-page.toml", LIST);
    let policy = fs::read(feeder.at("policy.toml")).unwrap();
    feeder.write("tree/deploy/feeder/policy.toml", policy);
    feeder.write("words", "");
    let output = feeder
        .command()
        .env("PLANGRAPH_SCRUB_WORDS", feeder.at("words"))
        .args([
            "settings-export",
            "--tree",
            "tree",
            "--out",
            "settings.json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&fs::read(feeder.at("settings.json")).unwrap()).unwrap()
}

/// The shipped service runs `feed --once --dry-run --record-shadow`.
#[test]
fn every_value_the_list_takes_from_the_feeder_is_read_from_its_scheduled_tick() {
    let feeder = Feeder::new(HOST);
    fs::create_dir_all(feeder.at(".config/plangraph")).unwrap();
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = true\ndecision = \"D-1\"\nstarts_per_hour = 4\nwriters = 2\nprojects = [\"plangraph\"]\n",
    );
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy.toml",
        format!(
            "live_host = \"{HOST}\"\nopen_pr_bound = 7\nlanding_backlog_max = 9\n\
             token_budget_per_hour = 1000000\n{policy}"
        ),
    );
    let tick = feeder
        .feed_command()
        .arg("--dry-run")
        .args(FIXED_FACTS)
        .arg("--record-shadow")
        .output()
        .unwrap();
    assert!(tick.status.success(), "{tick:?}");
    let document = export(&feeder);
    let row = |id: &str| {
        document["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("no {id} in {document:#}"))
    };
    let policy = |key: &str| row(&format!("deploy/feeder/policy.toml#{key}"));
    for (key, running) in [
        ("max_writers.fixture-writer", "1"),
        ("live_host", HOST),
        ("open_pr_bound", "7"),
        ("landing_backlog_max", "9"),
        ("token_budget_per_hour", "1000000"),
    ] {
        let found = policy(key);
        assert_eq!(found["running"], running, "{found}");
        assert_eq!(found["in_force"], "yes", "{found}");
    }
    assert_eq!(policy("quota_floor_percent")["in_force"], "yes");
    for key in ["live", "decision", "starts_per_hour", "writers", "projects"] {
        let found = row(&format!("feeder-live.toml#{key}"));
        assert_eq!(found["in_force"], "yes", "{found}");
    }
}
