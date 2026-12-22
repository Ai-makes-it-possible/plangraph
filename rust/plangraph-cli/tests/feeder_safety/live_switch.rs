//! The public command launches only on the one host the owner's site setting names.
use super::feeder_safety_support::{tick_row, Feeder, FIXED_FACTS, JOURNAL, MARKER};
use serde_json::{json, Value};
use std::fs;

const HOSTS: &str = ".config/plangraph/hosts.json";
const SITE: &str = ".config/plangraph/site.toml";
const GRANT: &str = "[feeder]\nlive_host = \"fixture-writer\"\nlive_decision = \"D-1234\"\n";
const QUEUED: &str = r#"{"status":"queued","run_id":"run-next"}"#;

/// A host whose registry entry names itself and which holds the given site file.
fn host(name: &'static str, site: &str) -> Feeder {
    let feeder = Feeder::new(name);
    feeder.write(HOSTS, json!({"self":name,"hosts":[]}).to_string());
    feeder.write(SITE, site);
    feeder
}

/// Run one tick through the public command.
fn tick(feeder: &Feeder, extra: &[&str]) -> (i32, Value) {
    let out = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .args(extra)
        .env("FIXTURE_RECEIPT", QUEUED)
        .output()
        .unwrap();
    assert!(!feeder.at("unexpected").exists(), "{out:?}");
    (out.status.code().unwrap(), tick_row(&out))
}

/// Require the dry-only refusal with no claim, start or tick record.
fn assert_held(feeder: &Feeder, failed: &[&str], case: &str) {
    let (code, row) = tick(feeder, &[]);
    assert_eq!(code, 2, "{case}: {row}");
    assert_eq!(row["reason"], "production_dry_only", "{case}: {row}");
    assert_eq!(row["refusals"], json!(["production_dry_only"]), "{case}");
    assert_eq!(row["failed_conditions"], json!(failed), "{case}: {row}");
    for file in ["claims", "releases", "spawns", JOURNAL] {
        assert!(!feeder.at(file).exists(), "{case}: {file}");
    }
}

#[test]
fn the_named_host_launches_and_records_the_decision() {
    let feeder = host("fixture-writer", GRANT);
    let (_, row) = tick(&feeder, &[]);
    assert_eq!(row["decision"], "pending", "{row}");
    assert_eq!(row["live_decision"], "D-1234", "{row}");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert_eq!(feeder.rows(JOURNAL), [row]);
}

#[test]
fn a_registry_alias_names_the_host() {
    let feeder = host("fixture-writer", &GRANT.replace("-writer\"", "-alias\""));
    feeder.write(
        HOSTS,
        r#"{"self":"fixture-writer","hosts":[{"id":"fixture-writer","aliases":["fixture-alias"]}]}"#,
    );
    let (_, row) = tick(&feeder, &[]);
    assert_eq!(row["decision"], "pending", "{row}");
}

#[test]
fn a_second_host_with_the_same_site_file_does_not_launch() {
    assert_held(
        &host("fixture-second", GRANT),
        &["not_named_host"],
        "second host",
    );
}

#[test]
fn identity_comes_from_the_host_registry() {
    let feeder = host("fixture-writer", GRANT);
    feeder.write(HOSTS, r#"{"self":"fixture-second","hosts":[]}"#);
    assert_held(&feeder, &["not_named_host"], "environment names the host");
    fs::remove_file(feeder.at(HOSTS)).unwrap();
    assert_held(&feeder, &["not_named_host"], "no registry");
    feeder.write(HOSTS, "invalid JSON");
    assert_held(&feeder, &["not_named_host"], "unreadable registry");
    let feeder = host("fixture-second", GRANT);
    feeder.write(HOSTS, r#"{"self":"fixture-writer","hosts":[]}"#);
    assert_held(&feeder, &["not_named_host"], "environment names another");
}

#[test]
fn the_switch_holds_the_named_host_and_leaves_dry_ticks_alone() {
    let feeder = host("fixture-writer", GRANT);
    feeder.write(MARKER, "");
    assert_held(&feeder, &["switch_present"], "switch");
    let (code, row) = tick(&feeder, &["--dry-run"]);
    assert_eq!(code, 0, "{row}");
    assert_eq!(row["decision"], "would_spawn", "{row}");
    assert!(row["live_decision"].is_null(), "{row}");
    assert!(row["failed_conditions"].is_null(), "{row}");
    feeder.write(SITE, "");
    assert_held(&feeder, &["no_setting", "switch_present"], "both");
}

#[test]
fn an_absent_or_malformed_setting_stays_dry() {
    let decision = |value: &str| GRANT.replace("\"D-1234\"", value);
    let named = |value: &str| GRANT.replace("\"fixture-writer\"", value);
    let cases = [
        String::new(),
        "[feeder]\nlive_host = \"fixture-writer\"\n".into(),
        "[feeder]\nlive_decision = \"D-1234\"\n".into(),
        named("\"\""),
        named("[\"fixture-writer\"]"),
        named("\"*\""),
        named("\"fixture-*\""),
        named("\"fixture-writer,fixture-second\""),
        decision("\"\""),
        decision("\"D-12\""),
        decision("\"D-12345\""),
        decision("\"1234\""),
        decision("\"D-abcd\""),
        decision("[\"D-1234\"]"),
        format!("{GRANT}[feeder"),
    ];
    let feeder = host("fixture-writer", "");
    for site in &cases {
        feeder.write(SITE, site);
        assert_held(&feeder, &["no_setting"], site);
    }
    fs::remove_file(feeder.at(SITE)).unwrap();
    assert_held(&feeder, &["no_setting"], "absent file");
    fs::create_dir(feeder.at(SITE)).unwrap();
    assert_held(&feeder, &["no_setting"], "unreadable file");
}
