use super::*;
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe::Disk;
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;

const NOW: i64 = 1_700_000_000;

/// Records `(run id, record host, age, path)` in a fresh spawner state.
fn home(records: &[(&str, &str, i64, &str)]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".local/state/plangraph/runs");
    std::fs::create_dir_all(&root).unwrap();
    for (index, (id, host, age, path)) in records.iter().enumerate() {
        let dir = root.join(format!("run-{index}"));
        std::fs::create_dir_all(&dir).unwrap();
        let reason = format!("disk_low: need 5 GiB free at {path}; available_bytes=1024");
        let row = json!({"run_id":id, "host":host, "status":"failed", "ended": NOW - age,
            "reason": reason});
        std::fs::write(dir.join("record.json"), row.to_string()).unwrap();
    }
    home
}

fn observe(home: &std::path::Path, free: Option<u64>) -> Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == ID).unwrap();
    let mut probe = FakeProbe {
        disk: free.map(|free| Disk {
            free,
            total: free * 2,
        }),
        ..Default::default()
    };
    probe.file("/work/a tree", 7, NOW, "");
    let env = Default::default();
    let roles = BTreeSet::new();
    let ctx = Context {
        check,
        config: &config,
        probe: &probe,
        env: &env,
        home,
        host: "build",
        roles: &roles,
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

const AMPLE: Option<u64> = Some(80_000_000_000);

#[test]
fn disk_refusal_alert_requires_three_distinct_events_and_live_free_bytes() {
    let path = "/work/a tree";
    let two = home(&[
        ("r1", "build", 60, path),
        ("r2", "build", 120, path),
        // A mirror of the same run, another host's run and an old event add nothing.
        ("r2", "build", 120, path),
        ("r3", "other", 60, path),
        ("r4", "build", 3601, path),
    ]);
    let seen = observe(two.path(), AMPLE);
    assert!(seen.signals.is_empty() && seen.complete, "{:?}", seen.blind);

    let three = home(&[
        ("r1", "build", 60, path),
        ("r2", "build", 120, path),
        ("r3", "build", 3600, path),
    ]);
    let seen = observe(three.path(), AMPLE);
    assert_eq!(seen.signals.len(), 1);
    assert_eq!(seen.signals[0].subject, "device-1");
    assert!(seen.signals[0].summary.contains(path));
    assert_eq!(seen.signals[0].evidence["refusals"], 3);
    assert_eq!(seen.signals[0].evidence["free_bytes"], 80_000_000_000_u64);
    // Exactly 20 GB and less are not ample.
    assert!(observe(three.path(), Some(20_000_000_000))
        .signals
        .is_empty());
    assert_eq!(observe(three.path(), Some(20_000_000_001)).signals.len(), 1);
    let unread = observe(three.path(), None);
    assert!(unread.signals.is_empty() && !unread.complete);
}

#[test]
fn refusals_at_a_path_that_is_gone_are_unknown_not_healthy() {
    let gone = "/work/gone";
    let records = home(&[
        ("r1", "build", 60, gone),
        ("r2", "build", 70, gone),
        ("r3", "build", 80, gone),
    ]);
    let seen = observe(records.path(), AMPLE);
    assert!(seen.signals.is_empty() && !seen.complete);
    assert!(seen.blind.unwrap().contains("cannot be read"));
}
