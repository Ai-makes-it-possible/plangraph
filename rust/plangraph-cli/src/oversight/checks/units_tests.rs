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
        "journalctl --user -u fixture.service --since -60min -p warning --output=json --output-fields=MESSAGE --no-pager"
            .into(),
        (0, rows),
    );
    let snapshot = properties("Result=success\nExecMainStatus=0\nActiveState=inactive\n").unwrap();
    let signals = noisy(&probe, &unit, &snapshot, 10).unwrap();
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].evidence["count"], 10);
}

/// A line of a key is no less secret under a header in an earlier message.
#[test]
fn repeated_lines_of_a_key_are_redacted_under_its_header() {
    let unit = monitored("fixture.service", None);
    let mut probe = FakeProbe::default();
    // Built from pieces, so that no scanner finds a key in this source.
    let header = ["-----BEGIN ", "PRIVATE", " KEY-----"].concat();
    let rows = std::iter::once(header.as_str())
        .chain(["synthetic body"; 12])
        .map(|line| serde_json::json!({ "MESSAGE": line }).to_string())
        .collect::<Vec<_>>()
        .join("\n");
    probe.commands.insert(
        "journalctl --user -u fixture.service --since -60min -p warning --output=json --output-fields=MESSAGE --no-pager"
            .into(),
        (0, rows),
    );
    let snapshot = properties("Result=success\nExecMainStatus=0\nActiveState=inactive\n").unwrap();
    let signals = noisy(&probe, &unit, &snapshot, 10).unwrap();
    assert!(signals.is_empty(), "{}", signals[0].evidence);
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

/// Every deployed timer has a period, including dynamically installed templates.
#[test]
fn every_deployed_timer_has_an_oversight_period() {
    use crate::oversight::config::{Config, BUILTIN};
    let config = Config::parse(BUILTIN).unwrap();
    let periods = config.timer_periods();
    let manifest = crate::deploy_manifest::Manifest::parse(super::units::MANIFEST).unwrap();
    let missing: Vec<_> = manifest
        .unit
        .iter()
        .filter(|family| family.not_deployed.is_none())
        .flat_map(|family| {
            family
                .installer
                .as_ref()
                .map_or(&family.files, |installer| &installer.renders)
        })
        .filter(|name| name.ends_with(".timer") && !periods.contains_key(name.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "missing configured periods: {missing:?}"
    );
}

/// A lost unit observation retains counters and still publishes known peer failures.
#[test]
fn unit_failure_preserves_other_units() {
    use crate::oversight::{checks::Context, config};
    use serde_json::json;
    let mut probe = FakeProbe::default();
    let units = [
        monitored("known.service", None),
        monitored("unreadable.service", None),
    ];
    probe.commands.insert(
        "systemctl --user show known.service --property=Result,ExecMainStatus,ActiveState,LastTriggerUSec,UnitFileState,LoadState".into(),
        (0, "Result=exit-code\nActiveState=failed\n".into()),
    );
    let ctx = Context {
        check: &Check::test("timer.failed", 60),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe: &probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: json!({"user/known.service":2,"user/unreadable.service":1}),
        now: 100,
        heartbeat_age: None,
    };
    let observation = evaluate_units(&ctx, &units, Vec::new()).unwrap();
    assert!(!observation.complete);
    assert!(observation.blind.unwrap().contains("unreadable.service"));
    assert_eq!(observation.signals[0].evidence["consecutive"], 3);
    assert_eq!(observation.data["user/unreadable.service"], 1);
}
