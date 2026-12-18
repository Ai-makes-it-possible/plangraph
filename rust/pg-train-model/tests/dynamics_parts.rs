#[path = "dynamics_support/mod.rs"]
mod support;
use pg_train_model::dynamics::*;
use support::*;

#[test]
fn a_conflicting_part_and_its_children_leave_an_open_train_and_a_dropped_part_can_be_readmitted() {
    let specs = vec![spec(1, None), spec(2, Some(0)), spec(4, None)];
    let mut m = Model::new(policy(3, 2, 1, Order::Oldest), specs);
    register_all(&mut m, [0, 1, 2]);
    ok(&mut m, Event::Select);
    assert_eq!(m.train_parts(0), [0, 1, 2]);
    ok(&mut m, Event::Conflict { train: 0, part: 0 });
    assert_eq!(m.train_parts(0), [2]);
    assert_eq!((m.status(0), m.status(1)), (Status::Ready, Status::Ready));
    ok(&mut m, Event::Drop { part: 0 });
    assert_eq!(m.status(0), Status::Dropped);
    start(&mut m, 0);
    assert_eq!(
        denied(&mut m, Event::Conflict { train: 0, part: 2 }),
        Denied::Phase
    );
    ok(&mut m, Event::Readmit { part: 0 });
    assert_eq!(m.status(0), Status::Ready);
    assert_eq!(denied(&mut m, Event::Readmit { part: 0 }), Denied::Phase);
}

#[test]
fn a_revert_takes_the_landed_children_with_it_and_moves_main() {
    let specs = vec![spec(1, None), spec(2, Some(0))];
    let mut m = Model::new(policy(2, 2, 1, Order::Oldest), specs);
    register_all(&mut m, [0, 1]);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    ci(&mut m, 0, true);
    ok(&mut m, Event::Settle { train: 0 });
    assert_eq!(m.main(), 1);
    ok(&mut m, Event::Revert { part: 0 });
    assert_eq!(
        (m.status(0), m.status(1), m.main()),
        (Status::Dropped, Status::Dropped, 2)
    );
    assert_eq!(denied(&mut m, Event::Revert { part: 0 }), Denied::Phase);
}

#[test]
fn dropping_the_root_of_a_three_part_stack_frees_every_part_above_it_from_the_retry_groups() {
    // The red single stack 0 <- 1 <- 2 is cut at its floor-half prefix.
    let specs = vec![spec(1, None), spec(2, Some(0)), spec(4, Some(1))];
    let mut m = Model::new(Policy::every_ready_rides(Order::Oldest), specs);
    register_all(&mut m, 0..3);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    ci(&mut m, 0, false);
    assert_eq!(m.pending_groups(), [vec![0], vec![1, 2]]);
    ok(&mut m, Event::Drop { part: 0 });
    assert_eq!((m.status(1), m.status(2)), (Status::Ready, Status::Ready));
    assert!(m.pending_groups().is_empty());
}

/// Compare every whole-stack boundary and use the first one when two are equally balanced.
#[test]
fn a_red_train_splits_at_the_first_most_balanced_stack_boundary() {
    // Stack sizes 2/2/1 have one best boundary, and 2/1/2 have two.
    for (fourth_parent, fifth_parent) in [(Some(2), None), (None, Some(3))] {
        let specs = [
            spec(1, None),
            spec(2, Some(0)),
            spec(4, None),
            spec(8, fourth_parent),
            spec(16, fifth_parent),
        ];
        let mut m = Model::new(Policy::every_ready_rides(Order::Oldest), specs);
        register_all(&mut m, 0..5);
        ok(&mut m, Event::Select);
        start(&mut m, 0);
        ci(&mut m, 0, false);
        assert_eq!(m.pending_groups(), [vec![0, 1], vec![2, 3, 4]]);
    }
}

/// An unregistered part with a missing parent cannot join an otherwise open train.
#[test]
fn a_join_with_an_out_of_range_parent_is_refused() {
    let specs = [spec(1, None), spec(2, Some(9))];
    let mut m = Model::new(Policy::every_ready_rides(Order::Oldest), specs);
    register_all(&mut m, [0]);
    ok(&mut m, Event::Select);
    assert_eq!(
        denied(&mut m, Event::Join { part: 1, train: 0 }),
        Denied::Dependency
    );
    assert_eq!(m.status(1), Status::Unregistered);
    assert_eq!(m.train_parts(0), [0]);
}

/// Reverting a landed ancestor removes all its descendants from queued retries.
#[test]
fn a_revert_frees_held_descendants_at_every_depth() {
    let specs = vec![
        spec(1, None),
        spec(2, Some(0)),
        spec(4, Some(1)),
        spec(8, Some(2)),
    ];
    let mut m = Model::new(Policy::every_ready_rides(Order::Oldest), specs);
    register_all(&mut m, 0..4);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    ci(&mut m, 0, false);
    assert_eq!(m.pending_groups(), [vec![0, 1], vec![2, 3]]);
    ok(&mut m, Event::StartRetry);
    ci(&mut m, 1, true);
    ok(&mut m, Event::Settle { train: 1 });
    assert_eq!(m.landed(), 2);
    assert_eq!((m.status(2), m.status(3)), (Status::Held, Status::Held));
    ok(&mut m, Event::Revert { part: 0 });
    assert_eq!(m.landed(), 0);
    assert_eq!((m.status(2), m.status(3)), (Status::Ready, Status::Ready));
    assert!(m.pending_groups().is_empty());
}

/// A legacy outcome can verify only the parts still landed from that train.
#[test]
fn a_relanded_part_requires_its_new_trains_outcome() {
    let mut m = Model::new(Policy::every_ready_rides(Order::Oldest), disjoint(2));
    register_all(&mut m, 0..2);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    ci(&mut m, 0, true);
    ok(&mut m, Event::SettleLegacy { train: 0 });
    ok(&mut m, Event::Revert { part: 1 });
    ok(&mut m, Event::Readmit { part: 1 });
    ok(&mut m, Event::Select);
    start(&mut m, 1);
    ci(&mut m, 1, true);
    ok(&mut m, Event::SettleLegacy { train: 1 });

    assert_eq!(
        denied(&mut m, Event::VerifyOutcome { train: 0 }),
        Denied::Phase
    );
    ok(&mut m, Event::VerifyOutcome { train: 1 });
}

#[test]
fn a_join_cannot_push_an_open_train_past_the_cap() {
    let mut pol = Policy::every_ready_rides(Order::Oldest);
    pol.cap = 3;
    let mut m = Model::new(pol, disjoint(4));
    register_all(&mut m, 0..4);
    ok(&mut m, Event::Select);
    assert_eq!(m.left_out(0), [(3, Disposition::Cap)]);
    assert_eq!(
        denied(&mut m, Event::Join { part: 3, train: 0 }),
        Denied::Phase
    );
    // With room again the same join is allowed.
    ok(&mut m, Event::Drop { part: 0 });
    ok(&mut m, Event::Join { part: 3, train: 0 });
    assert_eq!(m.train_parts(0), [1, 2, 3]);
}
