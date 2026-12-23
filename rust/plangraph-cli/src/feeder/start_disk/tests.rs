use super::*;
use std::path::PathBuf;

#[test]
fn feeder_disk_limit_uses_the_tighter_sample_and_propagates_a_mount_refusal() {
    let drives = |work| Ok(Drives { work, build: None });
    assert_eq!(disk_limit(100, drives(None)).unwrap(), 100);
    let space = DiskSpace {
        free: 80,
        total: 200,
    };
    let sample = || drives(Some((PathBuf::from("fixture"), space)));
    assert_eq!(disk_limit(100, sample()).unwrap(), 80);
    assert_eq!(disk_limit(50, sample()).unwrap(), 50);
    let reason = "disk_low: no eligible work mount";
    let lost = Err(io::Error::other(reason));
    assert_eq!(disk_limit(100, lost).unwrap_err(), reason);
    // A measured shortage is the tick's own refusal and stops no reading of the facts.
    let full = Err(io::ErrorKind::StorageFull.into());
    assert_eq!(disk_limit(100, full).unwrap(), 100);
}

/// Every writer of this computer that has not built counts, whatever name its record uses.
#[test]
fn builds_to_come_are_those_of_this_computer_that_have_not_built() {
    let runs: Vec<Run> = serde_json::from_value(serde_json::json!([
        {"host":"dell-build","role":"implement","status":"running"},
        {"host":"fixture-alias","role":"implement","status":"running",
         "fast_checks":{"status":"running"},"cargo_build":{"mount":"/work-a"}},
        {"host":"fixture-alias","role":"implement","status":"running","fast_checks":{"status":"passed"},
         "first_check_ended":true},
        {"host":"fixture-alias","role":"implement","status":"running","fast_checks":{"status":"running"},
         "first_check_ended":true},
        {"host":"fixture-alias","role":"implement","status":"running","fast_checks":{"status":"passed"}},
        {"host":"ws-build","role":"implement","status":"running"},
        {"host":"fixture-alias","role":"review","status":"running"}
    ]))
    .unwrap();
    let mut policy = Policy::default();
    policy
        .host_aliases
        .insert("fixture-alias".into(), "dell-build".into());
    let unbuilt = builds_to_come(&runs, "dell-build", &policy);
    let named = Unbuilt {
        cwd: None,
        build: Some(PathBuf::from("/work-a")),
    };
    assert_eq!(unbuilt, [Unbuilt::default(), named]);
}
