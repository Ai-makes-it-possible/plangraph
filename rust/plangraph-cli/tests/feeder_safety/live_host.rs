//! Which computer may start writers: the one the repository policy names.

use super::feeder_safety_support::tick_row;
use super::live::{
    assert_stays_dry, computer, live_computer, scheduled, starts, ON, POLICY, SETTING,
};
use plangraph_cli::feeder::FORMER_HOST_NAMES;
use serde_json::{json, Value};
use std::fs;

/// Only the computer the repository policy names may start, whatever its own setting says.
#[test]
fn only_the_live_host_starts() {
    let shipped: toml::Value =
        toml::from_str(include_str!("../../../../deploy/feeder/policy.toml")).unwrap();
    assert_eq!(shipped["live_host"].as_str(), Some("tower-1"));

    let feeder = computer("tower-1", Some("\"tower-1\""));
    feeder.write(SETTING, ON);
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["decision"], "spawned", "{row}");
    assert_eq!(starts(&feeder)[0]["computer"], "tower-1");

    for host in ["dell-build", "ws-build"] {
        let feeder = computer(host, Some("\"tower-1\""));
        assert_stays_dry(&feeder, "not_the_live_host:tower-1");
        feeder.write(SETTING, ON);
        assert_stays_dry(&feeder, "not_the_live_host:tower-1");
    }
}

/// The name is compared in its canonical form, so an alias of the host registry counts.
#[test]
fn an_alias_of_the_live_host_is_the_live_host() {
    let feeder = computer("coding", Some("\"tower-1\""));
    feeder.write(SETTING, ON);
    feeder.write(
        ".config/plangraph/hosts.json",
        json!({"self":"coding","hosts":[{"id":"coding","aliases":["tower-1"]}]}).to_string(),
    );
    let (_, row) = scheduled(&feeder);
    assert_eq!(row["live"]["held_by"], Value::Null, "{row}");
    assert_eq!(row["decision"], "spawned", "{row}");
}

/// Without a name no computer starts, and a list of names is no policy.
#[test]
fn without_one_live_host_every_computer_stays_dry() {
    for live_host in [None, Some("\"\""), Some("\" \"")] {
        let feeder = computer("tower-1", live_host);
        feeder.write(SETTING, ON);
        assert_stays_dry(&feeder, "no_live_host");
    }
    let feeder = computer("tower-1", Some("[\"tower-1\", \"dell-build\"]"));
    feeder.write(SETTING, ON);
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 2, "{row}");
    assert_eq!(row["reason"], "invalid policy", "{row}");
    assert_eq!(row["live"]["held_by"], "invalid_policy", "{row}");
    assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
}

/// A policy handed to the command never makes a computer live, not even the shipped path.
#[test]
fn a_policy_given_by_hand_never_starts() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    for policy in ["policy.toml", POLICY] {
        let output = feeder
            .command()
            .args(["feed", "--once", "--house-rules", "rules.md"])
            .args(["--policy", policy, "--record-shadow", "--live-facts"])
            .output()
            .unwrap();
        let row = tick_row(&output);
        assert_eq!(row["dry_run"], true, "{policy}: {row}");
        assert_eq!(row["live"]["held_by"], "policy_given_by_hand", "{row}");
        assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
    }
}

/// The name is read again before each claim, so taking it away stops the start.
#[test]
fn a_live_host_taken_away_stops_a_claimed_start() {
    let feeder = live_computer();
    feeder.write(SETTING, ON);
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write(
        "policy-on-claim",
        format!("live_host = \"tower-1\"\n{policy}"),
    );
    let (exit, row) = scheduled(&feeder);
    assert_eq!(exit, 0, "{row}");
    assert_eq!(row["reason"], "not_the_live_host:tower-1", "{row}");
    assert!(!feeder.at("spawns").exists());
    assert_eq!(feeder.rows("claims").len(), 1);
    assert!(!feeder.at("held-11").exists(), "the claim is given back");
    assert!(starts(&feeder).is_empty());
}

/// A former name and the registry id are one computer, for the live host, the start record and
/// the writers at the same time.
#[test]
fn a_former_name_is_the_same_computer_as_its_id() {
    for (former, id) in FORMER_HOST_NAMES {
        let named = format!("\"{id}\"");
        let feeder = computer(former, Some(&named));
        feeder.write(SETTING, ON);
        let (_, row) = scheduled(&feeder);
        assert_eq!(row["decision"], "spawned", "{former}: {row}");
        assert_eq!(starts(&feeder)[0]["computer"], id);

        let feeder = computer(former, Some(&named));
        feeder.write(SETTING, ON.replace("writers = 2", "writers = 1"));
        feeder.write(
            "runs.json",
            json!({"runs":[{"run_id":"run-parked","role":"implement","status":"running",
                "host":id,"writer_place_released":true}]})
            .to_string(),
        );
        let (_, row) = scheduled(&feeder);
        assert_eq!(row["reason"], "max_writers", "{former}: {row}");
        assert!(!feeder.at("claims").exists() && !feeder.at("spawns").exists());
    }
}
