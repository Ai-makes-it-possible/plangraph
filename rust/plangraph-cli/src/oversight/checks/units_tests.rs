use super::super::{config::Check, probe_fake::FakeProbe};
use super::units::*;
use crate::deploy_manifest::Scope;
use crate::oversight::finding::Severity;

fn monitored(name: &str, period: Option<i64>) -> Unit {
    Unit {
        name: name.into(),
        period,
        scope: Scope::User,
        expected: true,
    }
}

#[test]
fn failed_result_fires() {
    let check = Check::test("timer.failed", 300);
    let unit = monitored("fixture.service", None);
    let properties =
        properties("Result=exit-code\nExecMainStatus=2\nActiveState=failed\n").unwrap();
    let signals = failed(
        &check,
        "fixture",
        &unit,
        &properties,
        &mut Default::default(),
    )
    .unwrap();
    assert_eq!(signals[0].severity, Severity::Warn);
    assert_eq!(signals[0].subject, "fixture.service");
}

#[test]
fn late_timer_fires() {
    let mut check = Check::test("timer.late", 300);
    check.limit = 3;
    let unit = monitored("fixture.timer", Some(120));
    let properties = properties("UnitFileState=enabled\nLastTriggerUSec=1000\n").unwrap();
    assert!(late(&check, "fixture", &unit, &properties, 1359)
        .unwrap()
        .is_empty());
    assert_eq!(
        late(&check, "fixture", &unit, &properties, 1361).unwrap()[0].severity,
        Severity::Warn
    );
}

#[test]
fn exit_0_with_repeating_warning_fires() {
    let unit = monitored("fixture.service", None);
    let mut probe = FakeProbe::default();
    let rows = (0..10)
        .map(|i| {
            serde_json::json!({"MESSAGE": format!("keeper returned invalid JSON at attempt {i}")})
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    probe.commands.insert(
        "journalctl --user -u fixture.service --since -60min -p warning --output=json --no-pager"
            .into(),
        (0, rows),
    );
    let snapshot = properties("Result=success\nExecMainStatus=0\nActiveState=inactive\n").unwrap();
    let signals = noisy(&probe, &unit, &snapshot, 10).unwrap();
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].evidence["count"], 10);
}

#[test]
fn baseline_unit_is_silent_until_new_one() {
    let accepted = std::collections::BTreeSet::from(["user/fixture.service".into()]);
    let mut current = accepted.clone();
    assert!(new_failed("fixture", &current, &accepted).is_empty());
    current.insert("system/new.service".into());
    let signals = new_failed("fixture", &current, &accepted);
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].subject, "system/new.service");
}
