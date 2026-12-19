use super::{admit, reserve_now, Ports, Reservation, ToolError};
use serde_json::{json, Value};
use std::time::Duration;

struct Queue {
    clock: f64,
    current: Value,
    occupied: Option<Reservation>,
    pinned: bool,
}

impl Ports for Queue {
    /// Return the live route after the original slot holder has finished.
    fn route(&mut self) -> Result<Value, ToolError> {
        Ok(self.current.clone())
    }

    /// Model one stable wall and monotonic clock for this fixture.
    fn now(&self) -> f64 {
        self.clock
    }

    /// Free the original seat while the waiting request yields.
    fn sleep(&mut self, duration: Duration) {
        self.clock += duration.as_secs_f64();
        drop(self.occupied.take());
    }

    /// Model a caller that disallows any fallback.
    fn pinned(&self) -> bool {
        self.pinned
    }
}

/// A queued seat refuses a changed same-ID binding even when the old slot is now free.
#[test]
fn dequeued_review_skips_rebound_leg_and_admits_fresh_alternate() {
    let state = tempfile::tempdir().unwrap();
    let saved = json!({"id":"primary","harness":"agy","model":"saved","family":"gemini"});
    let changed = json!({"id":"primary","harness":"agy","model":"different","family":"gemini"});
    let alternate = json!({"id":"alternate","harness":"opencode","model":"opencode-go/muse-ember","family":"muse"});
    let policy =
        json!({"legs":{"primary":1,"alternate":1},"queue_wait_seconds":60,"poll_seconds":1});
    let mut queue = Queue {
        clock: pg_worker_core::run::finalize::now(),
        current: json!({"first_leg":changed,"legs":[changed,alternate],"seat_admission":policy}),
        occupied: reserve_now(state.path(), &saved, &policy).ok().flatten(),
        pinned: false,
    };
    assert!(queue.occupied.is_some());
    let initial = json!({"first_leg":saved,"legs":[saved,alternate],"seat_admission":policy});
    let (admitted, slot) = admit(state.path(), initial, &mut queue)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(admitted["first_leg"], alternate);
    assert_eq!(admitted["skipped"][0]["code"], "conflicting_binding");
    assert!(slot.is_some(), "the alternate has its own reservation");
    assert!(
        reserve_now(state.path(), &saved, &policy)
            .ok()
            .flatten()
            .is_some(),
        "the refused primary binding leaves its worker free"
    );
}

/// A strict pin refuses the rebound ID and never reserves the admitted alternate.
#[test]
fn dequeued_pinned_review_refuses_rebound_leg() {
    let state = tempfile::tempdir().unwrap();
    let saved = json!({"id":"primary","harness":"agy","model":"saved","family":"gemini"});
    let changed = json!({"id":"primary","harness":"agy","model":"different","family":"gemini"});
    let alternate = json!({"id":"alternate","harness":"opencode","model":"opencode-go/muse-ember","family":"muse"});
    let policy =
        json!({"legs":{"primary":1,"alternate":1},"queue_wait_seconds":60,"poll_seconds":1});
    let mut queue = Queue {
        clock: pg_worker_core::run::finalize::now(),
        current: json!({"first_leg":changed,"legs":[changed,alternate],"seat_admission":policy}),
        occupied: reserve_now(state.path(), &saved, &policy).ok().flatten(),
        pinned: true,
    };
    assert!(queue.occupied.is_some());
    let initial = json!({"first_leg":saved,"legs":[saved,alternate],"seat_admission":policy});
    let refusal = admit(state.path(), initial, &mut queue)
        .err()
        .unwrap()
        .into_error_data();
    assert_eq!(refusal.data.unwrap()["reason"], "conflicting_binding");
    assert!(reserve_now(state.path(), &alternate, &policy)
        .ok()
        .flatten()
        .is_some());
}
