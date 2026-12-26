use super::*;

/// A fresh failure has no borrowed reading, and reply identity and time are checked.
#[test]
fn probes_refuse_wrong_identity_skew_and_unreachable() {
    let probe: HostProbe = serde_json::from_value(serde_json::json!({
        "host_id":"target","ts_ms":100_000,"os":"fixture","mem_total_mb":8000,
        "mem_available_mb":6000,"swap_total_mb":0,"swap_free_mb":0,"cpus":6
    }))
    .unwrap();
    let matching = Sample::received("target", Some(probe.clone()), Some(130_000));
    assert_eq!(matching.received_at_ms, Some(130_000));
    assert!(matching.error.is_none());
    assert_eq!(matching.probe.unwrap().work_free_bytes, None);
    let skew = Sample::received("target", Some(probe.clone()), Some(131_000));
    assert_eq!(skew.error.as_deref(), Some("unknown: clock skew 31000 ms"));
    let wrong = Sample::received("wrong", Some(probe), Some(100_000));
    assert_eq!(wrong.error.as_deref(), Some("unknown: probe host mismatch"));
    let fresh_failure = Sample::received("target", None, Some(130_001));
    assert_eq!(
        fresh_failure.error.as_deref(),
        Some("unknown: host unreachable")
    );
    assert!(fresh_failure.probe.is_none());
    assert!(fresh_failure.received_at_ms.is_none());
}
