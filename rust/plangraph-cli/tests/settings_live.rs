//! Compare five Settings rows on three computers with the placement service reports.
use chrono::{DateTime, Utc};
use pg_worker_core::settings_receipt::{inventory, latest_by_host, REGISTRY};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const LIMITS: [&str; 2] = ["mem_floor_mb", "max_writers"];

/// Each computer reports two limits. Omitting any one still samples all three.
#[test]
fn every_sample_detects_a_wrong_reading_on_a_selected_computer() {
    let (page, reports) = fixture();
    for skip in 0..6 {
        assert!(compare(&page, &reports, HOSTS, NOW, skip).is_ok());
        let mut changed = page.clone();
        changed["settings"][(skip + 1) % 6]["running"] = json!("99");
        assert!(compare(&changed, &reports, HOSTS, NOW, skip).is_err());
    }
}

/// A missing or ambiguous observation cannot confirm a reading.
#[test]
fn rejects_stale_duplicate_missing_or_misattributed_evidence() {
    let (page, reports) = fixture();
    assert!(compare(&page, &reports, HOSTS, NOW + 1000, 5).is_err());
    assert!(compare(&page, &reports, ["one", "one", "two"], NOW, 5).is_err());
    let mut stale = reports.clone();
    stale["settings_loads"]["one"][0]["stale"] = json!(true);
    assert!(compare(&page, &stale, HOSTS, NOW, 5).is_err());
    let mut duplicate = page.clone();
    duplicate["settings"]
        .as_array_mut()
        .unwrap()
        .push(page["settings"][0].clone());
    assert!(compare(&duplicate, &reports, HOSTS, NOW, 5).is_err());
    for (field, wrong) in [
        ("hidden", json!(true)),
        ("seen_on", json!("two")),
        ("answered_at", json!("2000-01-01T00:00:00Z")),
        ("running", Value::Null),
        ("running", json!(10)),
        ("in_force", json!("yes")),
        ("registry_answer", json!(false)),
    ] {
        let mut changed = page.clone();
        changed["settings"][0][field] = wrong;
        assert!(
            compare(&changed, &reports, HOSTS, NOW, 5).is_err(),
            "{field}"
        );
    }
}

const HOSTS: [&str; 3] = ["one", "two", "three"];
const NOW: i64 = 1_800_000_000;

/// Include a file that differs from the service, so checking the file alone fails.
fn fixture() -> (Value, Value) {
    let time = DateTime::from_timestamp(NOW, 0).unwrap().to_rfc3339();
    let mut reports = json!({});
    let mut rows = Vec::new();
    for (index, host) in HOSTS.into_iter().enumerate() {
        let mut values = Vec::new();
        for (limit, name) in LIMITS.into_iter().enumerate() {
            let value = 10 + 2 * index + limit;
            values.push(json!({"key":["hosts",host,"caps",name],"value":value}));
            rows.push(json!({"id":format!("{REGISTRY}#hosts.{host}.caps.{name}"),
                "registry":true,"registry_answer":true,"hidden":false,"seen_on":host,
                "answered_at":time,"running":value.to_string(),"value":"9","in_force":"no"}));
        }
        reports["settings_loads"][host] = json!([{"file":REGISTRY,"source":"writer_placement_v1",
            "host":host,"at":NOW,"values":values}]);
    }
    (
        json!({"schema":1,"generated_at":time,"settings":rows}),
        reports,
    )
}

/// Parse the page's answer times without copying untrusted values into failures.
fn timestamp(value: &Value) -> Result<i64, &'static str> {
    value
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|at| at.timestamp())
        .ok_or("missing or invalid time")
}

/// Choose by computer and key before consulting what the page managed to publish.
fn compare(
    page: &Value,
    reports: &Value,
    hosts: [&str; 3],
    now: i64,
    skip: usize,
) -> Result<(), &'static str> {
    let at = timestamp(&page["generated_at"])?;
    if skip >= 6 || hosts.into_iter().collect::<BTreeSet<_>>().len() != 3 {
        return Err("need three distinct computers and a sample of five");
    }
    if page["schema"] != 1 || !(0..=900).contains(&now.saturating_sub(at)) {
        return Err("expected a recent Settings publication");
    }
    let rows = page["settings"].as_array().ok_or("missing settings")?;
    let answers = latest_by_host(inventory(reports, at));
    for (index, host) in hosts.into_iter().enumerate() {
        let receipts = answers.get(host).ok_or("missing computer")?;
        for (limit, name) in LIMITS.into_iter().enumerate() {
            if 2 * index + limit == skip {
                continue;
            }
            let key = ["hosts", host, "caps", name];
            let (time, value) = receipts
                .iter()
                .filter(|load| !load.stale)
                .find_map(|load| {
                    load.values
                        .iter()
                        .find(|r| r.key == key)
                        .map(|reading| (load.at, reading.value))
                })
                .ok_or("missing fresh placement report")?;
            let id = format!("{REGISTRY}#{}", key.join("."));
            let mut matching = rows.iter().filter(|row| row["id"] == id);
            let row = matching.next().ok_or("missing published row")?;
            let configured = row["value"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or("missing configured value")?;
            let running = value.to_string();
            let expected = if configured == value { "yes" } else { "no" };
            if matching.next().is_some()
                || row["hidden"] != false
                || row["registry"] != true
                || row["registry_answer"] != true
                || row["seen_on"] != host
                || timestamp(&row["answered_at"])? != time
                || row["running"].as_str() != Some(running.as_str())
                || row["in_force"] != expected
            {
                return Err("ambiguous or mismatched placement reading");
            }
        }
    }
    Ok(())
}

/// Draw uniformly from the six possible omissions, discarding the incomplete remainder.
fn omission() -> usize {
    loop {
        let mut byte = [0];
        getrandom::fill(&mut byte).expect("sample randomness");
        if byte[0] < 252 {
            return usize::from(byte[0] % 6);
        }
    }
}

/// Read the signed-in page and the private inventory used by that publication.
#[test]
#[ignore = "requires an authorized live release and its placement service reports"]
fn compare_live_settings() {
    use pg_worker_core::run::record_file::read_json;
    let folder =
        std::path::PathBuf::from(std::env::var_os("SETTINGS_PROOF_DIR").expect("proof directory"));
    let names = std::env::var("SETTINGS_PROOF_HOSTS").expect("three computer ids");
    let hosts = names.split(',').collect::<Vec<_>>();
    let [a, b, c] = hosts.as_slice() else {
        panic!("expected three computer ids")
    };
    let page = read_json(&folder.join("settings.json")).expect("read Settings");
    let reports = read_json(&folder.join("agents-view.json")).expect("read private inventory");
    let skip = omission();
    println!("Omitted position {} of six", skip + 1);
    compare(&page, &reports, [a, b, c], Utc::now().timestamp(), skip).expect("live comparison");
    println!(
        "Five readings agreed on three computers at {}",
        timestamp(&page["generated_at"]).unwrap()
    );
}
