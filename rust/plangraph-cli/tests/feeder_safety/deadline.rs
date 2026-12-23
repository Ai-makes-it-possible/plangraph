use super::*;

/// Force a selected Keeper read to stay in flight across the configured work cutoff.
fn deadline_tick(verb: &str, mode: &[&str]) -> Feeder {
    let feeder = Feeder::new("fixture-writer");
    let policy = fs::read_to_string(feeder.at("policy.toml")).unwrap();
    feeder.write("policy.toml", format!("tick_budget_seconds = 2\n{policy}"));
    let output = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .args(mode)
        .env("FIXTURE_SLOW_KEEPER_VERB", verb)
        .output()
        .unwrap();
    assert_eq!(
        fs::read_to_string(feeder.at("slow-keeper-started"))
            .as_deref()
            .ok(),
        Some(format!("{verb}\n").as_str()),
        "{output:?}"
    );
    let row = tick_row(&output);
    assert_eq!(row["reason"], "tick_deadline", "{row}");
    assert_eq!(row["refusals"], json!(["tick_deadline"]));
    assert_eq!(output.status.code(), Some(2), "{row}");
    feeder
}

/// The attempt-history read exposes expiry as the tick reason.
#[test]
fn keeper_deadline_attempts() {
    deadline_tick("attempts?fmt=json&since=1d", &["--dry-run"]);
}

/// The readback principal check exposes expiry without publishing a shadow sample.
#[test]
fn keeper_deadline_readback_whoami() {
    let feeder = deadline_tick("whoami?fmt=json", &["--readback"]);
    assert!(!feeder.at(STATE).join("shadow.json").exists());
}

/// The scheduled principal check preserves the deadline in the shadow journal.
#[test]
fn keeper_deadline_scheduled_whoami() {
    let feeder = deadline_tick("whoami?fmt=json", &["--dry-run", "--record-shadow"]);
    let shadow: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap()).unwrap();
    assert_eq!(shadow[0]["reason"], "tick_deadline");
    assert_eq!(shadow[0]["reason_code"], "tick_deadline");
}

/// The start budget read ends the tick like the other Keeper reads before admission.
#[test]
fn keeper_deadline_start_budget() {
    deadline_tick("feeder_backoff?fmt=json&project=plangraph", &["--dry-run"]);
}
