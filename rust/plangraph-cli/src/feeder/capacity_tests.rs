use super::*;
use std::io::{Error, ErrorKind};

/// A host profile can lower the writer cap and is named only when its ceiling binds.
#[test]
fn live_capacity_never_exceeds_the_policy_cap() {
    for (writer_ceiling, running_writers, expected, refusal) in [
        (None, 1, 3_usize, None),
        (Some(9), 1, 3, None),
        (Some(2), 1, 2, None),
        (Some(0), 1, 0, Some("no_writer_place: host_profile_ceiling")),
        (None, 3, 3, None),
        (Some(9), 3, 3, None),
        (Some(2), 2, 2, Some("no_writer_place: host_profile_ceiling")),
    ] {
        let mut policy = Policy::default();
        policy.max_writers.insert("fixture-writer".into(), 3);
        let mut facts: HostFacts = serde_json::from_value(serde_json::json!({
            "host": "fixture-writer", "running_writers": running_writers,
            "free_ram_bytes": 35_000_000_000u64,
            "free_disk_bytes": 20_000_000_000u64, "observed_at": 1000
        }))
        .unwrap();
        let budget = apply(
            &mut facts,
            &mut policy,
            Cpu {
                cpus: 12,
                load1: None,
                psi: true,
            },
            Limits {
                writer_ceiling,
                ..Limits::default()
            },
        )
        .unwrap();
        assert_eq!(budget.slots_by_ram, 8);
        assert_eq!(
            budget.new_writers_allowed,
            expected.saturating_sub(running_writers)
        );
        assert_eq!(budget.limit, Some(expected));
        assert_eq!(budget.refusal, refusal);
        assert_eq!(writer_limit(&facts.host, &policy), Some(expected));
    }
}

#[test]
fn only_a_missing_pressure_file_means_no_psi() {
    assert!(!psi_present::<()>(&Err(ErrorKind::NotFound.into())));
    for kind in [
        ErrorKind::PermissionDenied,
        ErrorKind::InvalidData,
        ErrorKind::NotADirectory,
        ErrorKind::Other,
    ] {
        assert!(psi_present::<()>(&Err(Error::from(kind))), "{kind:?}");
    }
    assert!(psi_present(&Ok(())));
}

#[test]
fn psi_text_gives_some_avg300_and_other_text_gives_none() {
    let text = "some avg10=63.12 avg60=65.26 avg300=70.15 total=21880727490\nfull avg300=0.00\n";
    assert_eq!(parse_cpu_pressure(text), Some(70.15));
    for bad in [
        "",
        "full avg300=3.0",
        "some avg10=1.0",
        "some avg300=NaN",
        "some avg300=101",
    ] {
        assert_eq!(parse_cpu_pressure(bad), None);
    }
}
