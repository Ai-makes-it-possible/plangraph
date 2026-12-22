/// Three writers share one build slot and one review seat within the capacity budget.
#[test]
fn capacity_queue_preserves_all_three_writer_heads() {
    use std::sync::{atomic::AtomicUsize, Arc, Barrier};
    let build = Arc::new(AtomicUsize::new(0));
    let review = Arc::new(AtomicUsize::new(0));
    let start = Arc::new(Barrier::new(3));
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..3)
            .map(|id| {
                let mut driver = fake(vec![BUSY, SLOT, BUSY, SLOT, BUSY, SLOT]);
                driver.shared_build = Some((Arc::clone(&build), id));
                driver.shared_review = Some((Arc::clone(&review), id));
                driver.review_busy = 4;
                let start = Arc::clone(&start);
                scope.spawn(move || {
                    start.wait();
                    let record = run(
                        &mut driver,
                        json!({"run_id": format!("run-{id}"),
                    "run_kind":"native-codex", "role":"implement"}),
                        "brief",
                    );
                    assert_eq!(record["status"], "completed", "{record}");
                    assert_eq!(driver.turns, 1);
                    assert_eq!(driver.stamped, ["head-1"]);
                    assert!(driver
                        .parked
                        .iter()
                        .any(|row| row["capacity_wait"]["phase"] == "review"));
                    assert!(driver
                        .parked
                        .iter()
                        .any(|row| row["capacity_wait"]["phase"] == "fast-checks"));
                    assert!(driver
                        .parked
                        .iter()
                        .all(|row| !crate::native_writer_policy::live_writer(row)));
                    assert!(driver.parked.iter().all(|row| row["status"] == "running"));
                    assert!(record["capacity_wait"].is_null());
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
}

/// A production-style wait cannot repeat checks indefinitely on a held target.
#[test]
fn sustained_fast_check_capacity_ends_at_the_per_head_limit() {
    let limit = wait::MAX_CAPACITY_REPEATS as usize;
    for refusal in [BUSY, SLOT, "cargo_lease_timeout: fixture target"] {
        let mut driver = Fake {
            park_checks_until: usize::MAX,
            ..fake(vec![refusal; limit + 2])
        };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(record["exit_code"], 4, "{record}");
        assert_eq!(record["fast_checks"]["status"], "unavailable");
        assert_eq!(record["last_capacity_wait"]["attempt"], limit);
        assert_eq!(driver.checked, vec!["head-1"; limit + 1]);
        assert_eq!(driver.turns, 1);
    }
}

/// A check failure remains red even when a test prints familiar capacity messages.
#[test]
fn affected_test_failures_with_capacity_text_get_the_writer_fix_turn() {
    for failure in [
        "plangraph fast-checks failed (exit status: 1):\nstdout:\ntest fixture ... FAILED\ncargo_lease_timeout",
        "plangraph fast-checks failed (exit status: 1):\nstderr:\nfixture panicked at test.rs:1: the run's cargo target is held by another process",
        "plangraph fast-checks failed (exit status: 1):\nstdout:\ncargo pool slots are busy",
    ] {
        let mut driver = Fake { park_checks_until: usize::MAX, ..fake(vec![failure]) };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(record["exit_code"], 0, "{record}");
        assert_eq!(driver.checked, ["head-1", "head-2"]);
        assert!(driver.prompts[1].contains(failure));
        assert!(driver.parked.is_empty());
    }
}

/// An excluded host is not checked again while replacements fail placement.
#[test]
fn host_busy_without_an_eligible_replacement_waits_then_ends() {
    let mut driver = Fake {
        park_checks_until: usize::MAX,
        no_replacement: true,
        ..fake(vec!["host_busy: fixture timeout"])
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 4, "{record}");
    assert_eq!(
        record["last_capacity_wait"]["attempt"],
        wait::MAX_CAPACITY_REPEATS
    );
    assert_eq!(record["fast_checks"]["status"], "unavailable");
    assert_eq!(driver.selected_hosts, ["idle"]);
}
