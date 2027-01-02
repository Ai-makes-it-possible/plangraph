//! A busy target is waited for in order, first come first served.
use crate::fixture::{script, Fixture};
use pg_worker_core::cargo_cache;
use std::{fs, time::Duration};

/// A busy target is waited for well past five seconds and the step then runs; it never fails for the wait.
#[test]
fn a_busy_target_is_waited_for_past_five_seconds_and_the_step_then_runs() {
    let mut fixture = Fixture::new();
    fixture.base.clone_from(&fixture.head);
    let artifact = fixture.cached_policy();
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    script(&artifact, "echo cached policy ran");
    let holder = cargo_cache::try_exclusive_lease(&fixture.target())
        .unwrap()
        .unwrap();
    let late = fixture.start("late", "", &fixture.head);
    late.row_within("wait", "target_busy", Duration::from_secs(4));
    std::thread::sleep(Duration::from_secs(7));
    drop(holder);
    let (status, _rows, detail) = late.finish();
    assert!(status.success(), "{detail}");
    assert!(detail.contains("PASS policy"), "{detail}");
    assert!(!detail.contains("lease_timeout"), "{detail}");
}

/// Three checks for one target run in the order they came, whichever of the waiters polls first.
#[test]
fn waiting_checks_get_the_target_in_the_order_they_came() {
    let fixture = Fixture::new();
    let first = fixture.start("first", "build", &fixture.head);
    first.row("active", "spawned");
    let second = fixture.start("second", "build", &fixture.head);
    second.row("wait", "target_busy");
    let third = fixture.start("third", "build", &fixture.head);
    third.row("wait", "target_busy");
    fixture.release("first");
    first.row("terminal", "completed");
    second.row("active", "spawned");
    assert!(
        third.rows.recv_timeout(Duration::from_millis(400)).is_err(),
        "the later check went first"
    );
    fixture.release("second");
    second.row("terminal", "completed");
    third.row("active", "spawned");
    fixture.release("third");
    third.row("terminal", "completed");
    for check in [first, second, third] {
        let (status, _rows, detail) = check.finish();
        assert!(status.success(), "{detail}");
    }
}
