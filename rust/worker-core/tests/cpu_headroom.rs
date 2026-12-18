use pg_worker_core::host_probe::CpuHeadroom;
use std::cmp::Ordering;

/// Capacity readings with no processors or invalid load are unusable.
#[test]
fn round3_cpu_headroom_filters_invalid_readings() {
    assert!(CpuHeadroom::new(Some(1.0), 0, None).is_none());
    for load in [f64::NAN, f64::INFINITY, -1.0] {
        assert!(CpuHeadroom::new(Some(load), 2, None).is_none());
    }
    for psi in [f64::NAN, -0.1, 100.1] {
        let reading = CpuHeadroom::new(Some(2.0), 4, Some(psi)).unwrap();
        assert_eq!(reading.psi_avg10, None);
        assert_eq!(
            reading.reason(8192),
            "cpu_headroom load_per_core=0.50 psi_avg10=unknown free_mb=8192"
        );
    }
}

/// Tie breaks compare load, then PSI, and preserve equal samples.
#[test]
fn round3_cpu_headroom_keeps_the_documented_tie_order() {
    let read = |load, psi| CpuHeadroom::new(Some(load), 2, Some(psi)).unwrap();
    assert_eq!(read(0.8, 70.0).compare(read(1.0, 70.0)), Ordering::Less);
    assert_eq!(read(1.0, 30.0).compare(read(1.0, 40.0)), Ordering::Less);
    assert_eq!(read(0.8, 80.0).compare(read(1.0, 20.0)), Ordering::Greater);
    assert_eq!(read(0.8, 40.0).compare(read(0.8, 40.0)), Ordering::Equal);
}
