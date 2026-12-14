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
