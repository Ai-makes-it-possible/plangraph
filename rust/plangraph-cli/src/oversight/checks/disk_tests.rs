use super::disk::{growth, low_space, Sample};
use crate::oversight::finding::Severity;

const GIB: u64 = 1 << 30;

/// Above the free-space floor is healthy and crossing each limit reports its severity.
#[test]
fn low_disk_space_fires_at_both_thresholds() {
    let check = |free| low_space("/fixture", "fixture", free, 5 * GIB, 2 * GIB);
    assert!(check(5 * GIB).is_none());
    assert_eq!(check(3 * GIB).unwrap().severity, Severity::Warn);
    assert_eq!(check(GIB).unwrap().severity, Severity::Urgent);
}

#[test]
fn three_gib_per_hour_with_eight_free_fires_warn() {
    let history = (0..4)
        .map(|hour| Sample {
            at: hour * 3600,
            bytes: 8 * GIB + hour as u64 * 3 * GIB,
        })
        .collect::<Vec<_>>();
    let finding = growth("/fixture", "build", &history, 8 * GIB, false).unwrap();
    assert_eq!(finding.severity, Severity::Warn);
}

#[test]
fn flat_usage_does_not_fire() {
    let history = (0..4)
        .map(|hour| Sample {
            at: hour * 3600,
            bytes: 8 * GIB,
        })
        .collect::<Vec<_>>();
    assert!(growth("/fixture", "build", &history, 8 * GIB, false).is_none());
}

#[test]
fn crash_dump_dir_over_one_gib_fires() {
    let history = [Sample {
        at: 10,
        bytes: GIB + 1,
    }];
    let finding = growth("/fixture", "crash", &history, 8 * GIB, true).unwrap();
    assert_eq!(finding.severity, Severity::Warn);
}

/// A partial directory size does not erase mount projections or replace a good sample.
#[cfg(target_os = "linux")]
#[test]
fn beta_regression_disk_growth_with_unreadable_scratch_subtree() {
    use super::super::{
        config::{Config, BUILTIN},
        probe::Disk,
        probe_fake::FakeProbe,
    };
    use serde_json::json;
    use std::path::Path;

    let config = Config::parse(BUILTIN).unwrap();
    let mut probe = FakeProbe {
        disk: Some(Disk {
            free: 8 * GIB,
            total: 32 * GIB,
        }),
        ..Default::default()
    };
    probe.file("/tmp", 1, 0, "");
    probe.file("/dev/shm", 2, 0, "");
    probe.commands.insert(
        "du --summarize --one-file-system --block-size=1 -- /tmp".into(),
        (1, "20\t/tmp\n".into()),
    );
    probe.commands.insert(
        "du --summarize --one-file-system --block-size=1 -- /dev/shm".into(),
        (0, "30\t/dev/shm\n".into()),
    );
    let history = json!({
        "free:/fixture": [{"at": 0, "bytes": 16 * GIB}],
        "root:/tmp": [{"at": 0, "bytes": 100}],
    });
    for command_error in [false, true] {
        if command_error {
            probe
                .commands
                .remove("du --summarize --one-file-system --block-size=1 -- /tmp");
        }
        let result = super::disk::evaluate(&super::Context {
            check: config
                .check
                .iter()
                .find(|check| check.id == "disk.growth")
                .unwrap(),
            config: &config,
            probe: &probe,
            env: &Default::default(),
            home: Path::new("/fixture"),
            host: "fixture",
            roles: &Default::default(),
            prior: history.clone(),
            now: 3600,
            heartbeat_age: None,
        })
        .unwrap();
        assert!(!result.complete && result.blind.is_some());
        assert!(result
            .signals
            .iter()
            .any(|signal| signal.subject == "/fixture"));
        assert_eq!(result.data["free:/fixture"].as_array().unwrap().len(), 2);
        assert_eq!(result.data["root:/tmp"], history["root:/tmp"]);
        assert_eq!(result.data["root:/dev/shm"][0]["bytes"], 30);
    }
}
