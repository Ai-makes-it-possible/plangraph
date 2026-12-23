use super::*;

#[test]
fn feeder_disk_limit_uses_the_tighter_sample_and_propagates_a_mount_refusal() {
    assert_eq!(disk_limit(100, Ok(None)).unwrap(), 100);
    let sample = || {
        Ok(Some((
            PathBuf::from("fixture"),
            DiskSpace {
                free: 80,
                total: 200,
            },
        )))
    };
    assert_eq!(disk_limit(100, sample()).unwrap(), 80);
    assert_eq!(disk_limit(50, sample()).unwrap(), 50);
    let reason = "disk_low: no eligible work mount";
    assert_eq!(
        disk_limit(100, Err(std::io::Error::other(reason))).unwrap_err(),
        reason
    );
}

/// Every writer of this computer that has not built counts, whatever name its record uses.
#[test]
fn writers_to_build_are_those_of_this_computer_that_have_not_built() {
    let runs: Vec<Run> = serde_json::from_value(serde_json::json!([
        {"host":"dell-build","role":"implement","status":"running"},
        {"host":"dell","role":"implement","status":"running",
         "fast_checks":{"status":"running"},"cargo_build":{"mount":"/work-a"}},
        {"host":"dell","role":"implement","status":"running","fast_checks":{"status":"passed"}},
        {"host":"ws-build","role":"implement","status":"running"},
        {"host":"dell","role":"review","status":"running"}
    ]))
    .unwrap();
    let policy = Policy::default();
    let count = |mount| writers_to_build(&runs, "dell-build", &policy, Path::new(mount));
    assert_eq!((count("/work-a"), count("/work-b")), (2, 1));
}
