//! A key over several journal rows stays out of the repeated-warning findings.
use super::units::{noisy, Unit};
use crate::deploy_manifest::Scope;
use crate::oversight::probe_fake::FakeProbe;
use serde_json::json;

#[test]
fn a_key_over_journal_rows_is_gone_and_ten_warnings_still_count() {
    let mark = |edge: &str| ["-----", edge, " TEST PRIVATE", " KEY-----"].concat();
    // Body lines of letters only, which no one-line rule would take for a secret.
    let body = ["inventedbodyone", "inventedbodytwo", "inventedbodythree"];
    let mut rows = Vec::new();
    for _ in 0..10 {
        rows.push(mark("BEGIN"));
        rows.extend(body.map(str::to_owned));
        rows.push(mark("END"));
        rows.push("disk probe slow".to_owned());
    }
    let journal: String = rows
        .iter()
        .map(|message| format!("{}\n", json!({ "MESSAGE": message })))
        .collect();
    let mut probe = FakeProbe::default();
    probe.commands.insert(
        "journalctl --user -u demo.service --since -60min -p warning --output=json \
         --output-fields=MESSAGE --no-pager"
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
    let signals = noisy(&probe, &unit, &healthy, 10).unwrap();
    let texts: Vec<_> = signals
        .iter()
        .map(|signal| signal.evidence["normalized"].as_str().unwrap())
        .collect();
    assert!(!texts.concat().contains("invented"), "{texts:?}");
    assert!(texts.contains(&"disk probe slow"), "{texts:?}");
}
