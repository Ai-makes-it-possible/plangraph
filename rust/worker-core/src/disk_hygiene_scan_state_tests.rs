use super::*;

fn row(reason: Option<&'static str>) -> Ranked {
    Ranked {
        reason,
        ..Ranked::default()
    }
}

/// A target that is in use or refused for good is passed by the scan, so the round reaches the
/// targets behind it and wraps; one whose state is unknown is not.
#[test]
fn a_candidate_refused_for_good_is_passed_by_the_scan() {
    for reason in [
        "busy",
        "leased",
        "unsafe",
        "hand_writer_root",
        "parked_output_protected",
    ] {
        assert!(done(&row(Some(reason))), "{reason}");
    }
    for reason in ["process_inventory_unreadable", "discovery_budget"] {
        assert!(!done(&row(Some(reason))), "{reason}");
    }
    let late = Ranked {
        late: true,
        ..row(Some("busy"))
    };
    assert!(
        !done(&late),
        "a row the ranking never reached is not settled"
    );
}

/// A young target with a stored size is settled: its size is known for the next round.
#[test]
fn a_young_target_with_a_stored_size_is_passed_by_the_scan() {
    let young = Ranked {
        cached: Some(10),
        ..row(Some("young"))
    };
    assert!(done(&young));
    assert!(!done(&row(Some("young"))));
}
