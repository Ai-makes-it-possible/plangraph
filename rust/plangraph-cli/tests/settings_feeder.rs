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
            "live_host = \"{HOST}\"\nbatch_max_items = 5\nopen_pr_bound = 7\nlanding_backlog_max = 9\n\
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
    let policy = |key: &str| row(&document, &format!("deploy/feeder/policy.toml#{key}"));
    for (key, running) in [
        ("max_writers.fixture-writer", "1"),
        ("batch_max_items", "5"),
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
    for key in ["decision", "starts_per_hour", "writers", "projects"] {
        let found = row(&document, &format!("feeder-live.toml#{key}"));
        assert_eq!(found["in_force"], "yes", "{found}");
    }
    let found = row(&document, "feeder-live.toml#live");
    assert_eq!(found["running"], "true, dry run", "{found}");
    assert_eq!(found["in_force"], "no", "{found}");
}

/// The row of this id in an export.
fn row<'a>(document: &'a Value, id: &str) -> &'a Value {
    document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("no {id} in {document:#}"))
}

/// The scheduled tick reports an omitted token ceiling as an explicit null.
#[test]
fn the_scheduled_tick_reports_an_unset_token_budget_in_force() {
    let feeder = Feeder::new(HOST);
    let tick = feeder
        .feed_command()
        .arg("--dry-run")
        .args(FIXED_FACTS)
        .arg("--record-shadow")
        .output()
        .unwrap();
    assert!(tick.status.success(), "{tick:?}");
    let document = export(&feeder);
    for key in ["token_budget_per_hour", "live_host"] {
        let setting = row(&document, &format!("deploy/feeder/policy.toml#{key}"));
        assert_eq!(setting["running"], "not set", "{setting}");
        assert_eq!(setting["in_force"], "yes", "{setting}");
    }
    let live = row(&document, "feeder-live.toml#decision");
    assert_eq!(live["in_force"], "unknown", "{live}");
}

/// A tick that asks to start writers and may not is as dry as one asked to run dry.
#[test]
fn a_held_tick_is_named_beside_the_live_setting() {
    let feeder = Feeder::new(HOST);
    fs::create_dir_all(feeder.at(".config/plangraph")).unwrap();
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = true\ndecision = \"D-1\"\nstarts_per_hour = 4\nwriters = 2\nprojects = [\"plangraph\"]\n",
    );
    let tick = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .arg("--record-shadow")
        .output()
        .unwrap();
    assert!(tick.status.success(), "{tick:?}");
    let document = export(&feeder);
    let found = row(&document, "feeder-live.toml#live");
    let running = found["running"].as_str().unwrap_or_default();
    assert!(running.starts_with("true, dry run, held: "), "{found}");
    assert_eq!(found["in_force"], "no", "{found}");
}

/// The cap may stand in the policy under a name the computer had before.
#[test]
fn a_cap_keyed_by_a_former_computer_name_is_the_one_the_feeder_reports() {
    let registry = r#"{"version":1,"self":"fixture-writer","hosts":[{"id":"fixture-writer","aliases":["fixture-former"]}]}"#;
    let by_policy = "[host_aliases]\nfixture-former = \"fixture-writer\"\n";
    for (hosts, aliases) in [(Some(registry), ""), (None, by_policy)] {
        let feeder = Feeder::new(HOST);
        fs::create_dir_all(feeder.at(".config/plangraph")).unwrap();
        if let Some(hosts) = hosts {
            feeder.write(".config/plangraph/hosts.json", hosts);
        }
        let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
        let former = policy.replace("fixture-writer = 1", "fixture-former = 1");
        feeder.write("policy.toml", format!("{former}{aliases}"));
        let tick = feeder
            .feed_command()
            .arg("--dry-run")
            .args(FIXED_FACTS)
            .arg("--record-shadow")
            .output()
            .unwrap();
        assert!(tick.status.success(), "{tick:?}");
        let document = export(&feeder);
        let found = row(
            &document,
            "deploy/feeder/policy.toml#max_writers.fixture-former",
        );
        assert_eq!(found["running"], "1", "{found}");
        assert_eq!(found["in_force"], "yes", "{found}");
    }
}
