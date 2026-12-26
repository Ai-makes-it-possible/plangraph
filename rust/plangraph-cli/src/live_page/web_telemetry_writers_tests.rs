use super::*;
use pg_worker_core::resource_history::{HOUR, SLOT};

/// One computer with the given writers running.
fn inventory(writers: usize) -> Value {
    let agents = vec![json!({"role":"implement","state":"running"}); writers];
    json!({"hosts":[{"host":"fixture-node","last_contact_at":"observed","readable":true,
        "failed_sources":[],"agents":agents}]})
}

/// The named chart as the page file holds it.
fn chart(charts: Vec<Chart>, id: &str) -> Value {
    json!(charts)
        .as_array()
        .unwrap()
        .iter()
        .find(|chart| chart["id"] == id)
        .unwrap()
        .clone()
}

#[test]
fn telemetry_shows_hourly_writers_per_computer_for_the_last_week() {
    let now = 20 * DAY + 2 * HOUR;
    let frames = [
        Frame::capture(13 * DAY, &inventory(9)),
        Frame::capture(20 * DAY, &inventory(1)),
        Frame::capture(20 * DAY + SLOT, &inventory(2)),
        Frame::capture(20 * DAY + 2 * HOUR, &inventory(0)),
    ];
    let writers = chart(load(&inventory(0), Ok(&frames), 0, now), "writers");
    assert_eq!(writers["step"], HOUR);
    assert_eq!(writers["series"][0]["computer"], "fixture-node");
    assert_eq!(
        writers["series"][0]["values"],
        json!([
            {"at":20 * DAY,"value":1.5,"samples":2},
            {"at":20 * DAY + 2 * HOUR,"value":0.0,"samples":1}
        ])
    );
    let idle = [Frame::capture(20 * DAY, &inventory(0))];
    let writers = chart(load(&inventory(0), Ok(&idle), 0, now), "writers");
    assert_eq!(writers["series"], json!([]));
    assert!(writers["missing"]
        .as_str()
        .unwrap()
        .starts_with("No listed agent had a recorded writer role"));
}

#[test]
fn telemetry_names_the_state_of_the_agent_samples() {
    let frames = [Frame::capture(20 * DAY, &inventory(1))];
    let reason = |history, now| samples_reason(history, 900, now);
    assert_eq!(reason(Ok(&frames[..]), 20 * DAY + 900), None);
    assert_eq!(
        reason(Ok(&frames[..]), 20 * DAY + 901).as_deref(),
        Some("Agent readings: last record of 1970-01-21.")
    );
    assert_eq!(
        reason(Ok(&[]), DAY).as_deref(),
        Some("Agent readings: empty, nothing recorded yet.")
    );
    assert_eq!(
        reason(Err(page::COLLECTOR_INACTIVE), DAY).as_deref(),
        Some("Agent readings: no source set.")
    );
    assert_eq!(
        reason(Err("The resource history store could not be read."), DAY).as_deref(),
        Some("Agent readings: unreadable.")
    );
}
