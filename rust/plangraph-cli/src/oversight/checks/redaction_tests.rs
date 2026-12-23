//! A key over several journal rows stays out of the repeated-warning findings.
use super::units::{noisy, Unit};
use crate::deploy_manifest::Scope;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;

#[test]
fn a_key_over_journal_rows_is_gone_and_ten_warnings_still_count() {
    let mark = |edge: &str| ["-----", edge, " TEST PRIVATE", " KEY-----"].concat();
    // Body lines of letters only, which no one-line rule would take for a secret.
    let body = [
        "one", "two", "three", "four", "five", "six", "seven", "eight",
    ]
    .map(|line| format!("inventedbody{line}"));
    let mut rows = Vec::new();
    for _ in 0..10 {
        // A block of ten rows, with words before the marker on its first one.
        rows.push(format!("loading the key {}", mark("BEGIN")));
        rows.extend(body.clone());
        rows.push(mark("END"));
        rows.push("disk probe slow".to_owned());
    }
    let journal: String = rows
        .iter()
        .map(|message| format!("{}\n", json!({ "MESSAGE": message, "PRIORITY": "4" })))
        .collect();
    let texts = warnings(journal);
    assert!(!texts.concat().contains("invented"), "{texts:?}");
    assert!(texts.contains(&"disk probe slow".to_owned()), "{texts:?}");
}

/// The repeated warnings that the check reads out of `journal`.
fn warnings(journal: String) -> Vec<String> {
    let mut probe = FakeProbe::default();
    probe.commands.insert(
        "journalctl --user -u demo.service --since -120min --output=json \
         --output-fields=MESSAGE,PRIORITY --no-pager --all"
            .into(),
        (0, journal),
    );
    let unit = Unit {
        name: "demo.service".into(),
        scope: Scope::User,
        period: None,
        expected: false,
    };
    let healthy = [("ExecMainStatus".to_owned(), "0".to_owned())].into();
    let signals = noisy(&probe, &unit, &healthy, 10, 10_000).unwrap();
    signals
        .iter()
        .map(|signal| signal.evidence["normalized"].as_str().unwrap().to_owned())
        .collect()
}

/// The first row of a key has no warning priority, the key has no end, and text stands before it.
#[test]
fn a_key_whose_first_row_is_no_warning_stays_out_of_the_findings() {
    let begin = ["-----", "BEGIN TEST PRIVATE", " KEY-----"].concat();
    let row = |message: &str, priority: &str, seconds: u64| {
        let at = (seconds * 1_000_000).to_string();
        format!(
            "{}\n",
            json!({"MESSAGE":message, "PRIORITY":priority, "__REALTIME_TIMESTAMP":at})
        )
    };
    let mut journal = String::new();
    for _ in 0..10 {
        journal += &row("before the key", "4", 9_000);
    }
    journal += &row(&begin, "6", 6_000);
    for _ in 0..10 {
        journal += &row("inventedbody", "4", 9_000);
    }
    assert_eq!(warnings(journal), ["before the key"]);
}
