//! Repeats of one split review from other checkouts.
use super::fixture::{Review, ITEMS, PRIMARY};
use serde_json::Value;
use std::{
    thread,
    time::{Duration, Instant},
};

fn sorted_attempts(review: &Review) -> Vec<Vec<String>> {
    let mut slots = review.saved_attempts();
    slots.sort();
    slots
}

fn blocked_item(review: &Review) -> Vec<Value> {
    let mut requests = review.requests();
    requests.retain(|request| request["key"] == ITEMS[0].0);
    requests
}

/// `plangraph review` cuts a fresh checkout for every call, and each call is the same review.
#[test]
fn a_repeat_from_another_checkout_joins_the_same_review() {
    let mut review = Review::start();
    let first = review.begin(60);
    let deadline = Instant::now() + Duration::from_secs(30);
    while review.running(PRIMARY).is_empty() {
        assert!(Instant::now() < deadline, "no seat started");
        thread::sleep(Duration::from_millis(20));
    }
    review.fresh_checkout();
    let second = review.begin(60);
    thread::sleep(Duration::from_millis(500));
    review.release(PRIMARY, "finding");
    let (first, second) = (Review::finish(first), Review::finish(second));
    assert_eq!(first["verdict"], "REQUEST_CHANGES", "{first}");
    assert_eq!(second["verdict"], "REQUEST_CHANGES", "{second}");
    let slots = sorted_attempts(&review);
    assert_eq!(slots.len(), 3, "{slots:?}");
    assert!(
        slots.iter().all(|attempts| attempts.len() == 1),
        "{slots:?}"
    );
    // A new seat would now pass, so only the saved dissent can block the next checkout.
    review.release(PRIMARY, "pass");
    review.fresh_checkout();
    let third = review.dispatch(false, 60);
    assert_eq!(third["verdict"], "REQUEST_CHANGES", "{third}");
    assert_eq!(sorted_attempts(&review), slots, "{third}");
    assert_eq!(blocked_item(&review).len(), 1, "{:?}", review.requests());
}
