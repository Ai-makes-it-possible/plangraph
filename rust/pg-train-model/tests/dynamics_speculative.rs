//! A speculative train can promote once main reaches its predecessor's verified merge.
#[path = "dynamics_support/mod.rs"]
mod support;
use pg_train_model::dynamics::*;
use support::*;

/// Train 0 is under test and two more parts are ready.
fn pipeline(policy: Policy) -> Model {
    let mut m = Model::new(policy, disjoint(5));
    register_all(&mut m, 0..2);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    register_all(&mut m, 2..4);
    m
}

fn tested_ff() -> Policy {
    Policy::every_ready_rides(Order::Oldest)
}

#[test]
fn a_candidate_is_built_on_the_unlanded_train_and_tested_meanwhile() {
    let mut m = pipeline(tested_ff());
    assert_eq!(denied(&mut m, Event::Select), Denied::OrdinaryOpen);
    assert_eq!(ok(&mut m, Event::Speculate { pred: 0 }), Outcome::Train(1));
    assert_eq!(
        (m.train_parts(1), m.train_ci(1)),
        (&[2, 3][..], Ci::Running)
    );
    // One candidate at a time, and parts in no other train.
    assert_eq!(
        denied(&mut m, Event::Speculate { pred: 0 }),
        Denied::OrdinaryOpen
    );
    assert_eq!(m.train_parts(0), [0, 1]);
}

#[test]
fn a_candidate_requires_its_exact_predecessor_on_main() {
    let mut m = pipeline(tested_ff());
    ok(&mut m, Event::Speculate { pred: 0 });
    ci(&mut m, 1, true);
    // The predecessor has not landed: main's tip is not the commit the candidate sits on.
    assert_eq!(denied(&mut m, Event::Promote { train: 1 }), Denied::Phase);
    assert_eq!(denied(&mut m, Event::Settle { train: 1 }), Denied::Phase);
    ci(&mut m, 0, true);
    ok(&mut m, Event::Settle { train: 0 });
    ok(&mut m, Event::Promote { train: 1 });
    assert_eq!((m.landed(), m.main()), (4, 2));
}

/// A green speculative train waits for explicit verification after legacy settlement.
#[test]
fn a_candidate_cannot_promote_until_a_legacy_predecessor_is_verified() {
    let mut m = pipeline(tested_ff());
    ok(&mut m, Event::Speculate { pred: 0 });
    ci(&mut m, 1, true);
    ci(&mut m, 0, true);
    ok(&mut m, Event::SettleLegacy { train: 0 });
    assert_eq!(
        denied(&mut m, Event::Promote { train: 1 }),
        Denied::Unverified
    );
    assert_eq!((m.landed(), m.main()), (2, 1));
    ok(&mut m, Event::VerifyOutcome { train: 0 });
    ok(&mut m, Event::Promote { train: 1 });
    assert_eq!((m.landed(), m.main()), (4, 2));
}

/// Successive speculative cuts can invalidate an earlier count-based overlap reason.
#[test]
fn speculative_cuts_revoke_a_predecessors_stale_overlap_verification() {
    let specs = [spec(1, None); 5];
    let mut m = Model::new(policy(2, 10, 0, Order::Count), specs);
    register_all(&mut m, 0..5);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    assert_eq!(m.train_parts(0), [0]);
    ok(&mut m, Event::Speculate { pred: 0 });
    ci(&mut m, 1, false);
    ok(&mut m, Event::Speculate { pred: 0 });
    assert_eq!(m.train_parts(2), [2, 3]);
    assert!(m.left_out(2).contains(&(4, Disposition::Target)));
    assert_eq!(
        denied(&mut m, Event::VerifyLeftOut { train: 0, part: 4 }),
        Denied::Disposition
    );
    ci(&mut m, 0, true);
    assert_eq!(
        denied(&mut m, Event::Settle { train: 0 }),
        Denied::Unverified
    );
    assert_eq!((m.landed(), m.main()), (0, 0));
}

#[test]
fn a_candidate_whose_predecessor_is_no_longer_mains_tip_is_discarded() {
    for landed_first in [false, true] {
        let mut m = pipeline(tested_ff());
        ok(&mut m, Event::Speculate { pred: 0 });
        if landed_first {
            ci(&mut m, 0, true);
            ok(&mut m, Event::Settle { train: 0 });
        }
        ok(&mut m, Event::MainMove { paths: 0 });
        assert!(m.train_closed(1));
        assert_eq!((m.status(2), m.status(3)), (Status::Ready, Status::Ready));
        assert_eq!(denied(&mut m, Event::Promote { train: 1 }), Denied::Phase);
    }
}

#[test]
fn any_change_to_the_predecessor_discards_the_candidate() {
    let changes = [
        Event::Amend { train: 0 },
        Event::Rebuild { train: 0 },
        Event::CiRedFix { train: 0, run: 1 },
        Event::CiResult {
            train: 0,
            run: 1,
            green: false,
        },
        Event::CiRed {
            train: 0,
            run: 1,
            culprit: 0,
        },
    ];
    for change in changes {
        let mut m = pipeline(tested_ff());
        ok(&mut m, Event::Speculate { pred: 0 });
        ok(&mut m, change.clone());
        assert!(m.train_closed(1), "{change:?} left the candidate alive");
        assert_eq!(m.status(2), Status::Ready);
    }
}

#[test]
fn a_pull_request_merge_cannot_promote_even_when_it_preserves_the_predecessor_tree() {
    let mut p = tested_ff();
    p.landing = Landing::PrMerge;
    let mut m = pipeline(p);
    ok(&mut m, Event::Speculate { pred: 0 });
    ci(&mut m, 1, true);
    ci(&mut m, 0, true);
    ok(&mut m, Event::Settle { train: 0 });
    assert_eq!(denied(&mut m, Event::Promote { train: 1 }), Denied::Mode);
    assert_eq!((m.landed(), m.main()), (2, 1));
}

/// Neither kind of red result queues retries for a speculative train.
#[test]
fn a_red_candidate_is_discarded_and_changes_nothing_on_main() {
    for names_culprit in [false, true] {
        let mut m = pipeline(tested_ff());
        ok(&mut m, Event::Speculate { pred: 0 });
        let outcome = if names_culprit {
            red(&mut m, 1, 2)
        } else {
            ci(&mut m, 1, false)
        };
        assert_eq!(outcome, Outcome::Discarded);
        assert_eq!(m.train_ci(0), Ci::Running);
        assert!(m.pending_groups().is_empty());
        assert_eq!(
            (m.status(2), m.status(3), m.main()),
            (Status::Ready, Status::Ready, 0)
        );
    }
}

#[test]
fn a_candidate_that_was_amended_after_its_ci_cannot_be_promoted() {
    let mut m = pipeline(tested_ff());
    ok(&mut m, Event::Speculate { pred: 0 });
    ci(&mut m, 1, true);
    ok(&mut m, Event::Amend { train: 1 });
    ci(&mut m, 0, true);
    ok(&mut m, Event::Settle { train: 0 });
    assert_eq!(
        denied(&mut m, Event::Promote { train: 1 }),
        Denied::TreeChanged
    );
}

#[test]
fn retry_precedence_holds_over_a_candidate() {
    let mut m = pipeline(tested_ff());
    ci(&mut m, 0, false);
    assert_eq!(denied(&mut m, Event::Speculate { pred: 0 }), Denied::Phase);
    ok(&mut m, Event::StartRetry);
    assert_eq!(denied(&mut m, Event::Speculate { pred: 1 }), Denied::Phase);
}

#[test]
fn a_candidate_is_never_rebuilt_in_place() {
    let mut m = pipeline(tested_ff());
    ok(&mut m, Event::Speculate { pred: 0 });
    assert_eq!(denied(&mut m, Event::Rebuild { train: 1 }), Denied::Phase);
}

#[test]
fn a_candidate_whose_verification_was_lost_cannot_be_promoted() {
    let mut m = Model::new(policy(1, 5, 0, Order::Oldest), disjoint(4));
    register_all(&mut m, 0..4);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    // The candidate takes part 1 and records parts 2 and 3 as left out at the target.
    assert_eq!(ok(&mut m, Event::Speculate { pred: 0 }), Outcome::Train(1));
    assert_eq!(m.left_out(1).len(), 2);
    ci(&mut m, 1, true);
    ok(&mut m, Event::OmitLeftOut { train: 1, part: 2 });
    ci(&mut m, 0, true);
    ok(&mut m, Event::Settle { train: 0 });
    assert_eq!(
        denied(&mut m, Event::Promote { train: 1 }),
        Denied::Unverified
    );
    assert!(m.invariants_hold());
}

#[test]
fn a_candidate_cannot_start_on_a_predecessor_built_on_a_main_that_has_moved() {
    let mut m = pipeline(tested_ff());
    ok(&mut m, Event::MainMove { paths: 0 });
    assert_eq!(denied(&mut m, Event::Speculate { pred: 0 }), Denied::Stale);
    // Rebuilt and tested again, the predecessor is a base.
    ok(&mut m, Event::Rebuild { train: 0 });
    start(&mut m, 0);
    assert_eq!(ok(&mut m, Event::Speculate { pred: 0 }), Outcome::Train(1));
}

/// A normally settled parent invalidates a sealed candidate's reason for excluding its child.
#[test]
fn verified_predecessor_invalidates_candidate_disposition() {
    let specs = vec![spec(1, None), spec(2, Some(0)), spec(4, None)];
    let mut m = Model::new(policy(1, 5, 0, Order::Oldest), specs);
    register_all(&mut m, [0, 1, 2]);
    ok(&mut m, Event::Select);
    start(&mut m, 0);
    ok(&mut m, Event::Speculate { pred: 0 });
    assert_eq!(
        m.left_out(1),
        [(1, Disposition::ParentNotLanded { parent: 0 })]
    );
    ci(&mut m, 1, true);
    ci(&mut m, 0, true);
    ok(&mut m, Event::Settle { train: 0 });
    assert_eq!(
        denied(&mut m, Event::VerifyComplete { train: 1 }),
        Denied::Disposition
    );
    assert_eq!(
        denied(&mut m, Event::Promote { train: 1 }),
        Denied::Unverified
    );
}
