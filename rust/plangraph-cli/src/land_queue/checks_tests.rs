//! Landing checks run side by side, at most four, and a young answer for the same head is used
//! again. A HIGH counts wherever a review writes it.
use super::{
    checks::side_by_side,
    tests::fixture::{refusals, Fixture},
    votes::names_high,
};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

#[test]
fn checks_run_side_by_side_and_at_most_four() {
    let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let items: Vec<u64> = (0..12).collect();
    let results = side_by_side(&items, |item| {
        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
        most.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(30));
        running.fetch_sub(1, Ordering::SeqCst);
        item * 2
    });
    assert_eq!(results, (0..12).map(|item| item * 2).collect::<Vec<_>>());
    assert_eq!(most.load(Ordering::SeqCst), 4);
}

fn one() -> Fixture {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/a.txt", "text\n")]);
    fixture.review(&head, "openai", "VERDICT: PASS\n");
    fixture
}

#[test]
fn a_local_answer_is_used_again_for_thirty_minutes() {
    let mut fixture = one();
    let calls = |fixture: &mut Fixture, now| {
        fixture.now = now;
        let before = fixture.python_calls.load(Ordering::SeqCst);
        let record = fixture.run(false).unwrap();
        assert!(refusals(&record, 1).is_empty(), "{record}");
        fixture.python_calls.load(Ordering::SeqCst) - before
    };
    let first = calls(&mut fixture, 1_000);
    let again = calls(&mut fixture, 1_000 + 1_799);
    let later = calls(&mut fixture, 1_000 + 1_800);
    // The keeper's family names are asked each tick; the writers of the head are not.
    assert!(again < first, "{first} {again}");
    assert_eq!(later, first);
}

#[test]
fn a_high_counts_wherever_the_review_writes_it() {
    for text in [
        "Severity: HIGH, the gate is skipped",
        "| 1 | HIGH | the queue is read twice |",
        "I found one HIGH problem.",
        "`HIGH`: the refusal is lost",
        "The fix is not complete and HIGH stays.",
        "Severity HIGH: no test covers the refusal",
        "MED: none. HIGH: the token is printed.",
        "MED 0 HIGH 1",
    ] {
        assert!(names_high(text), "{text}");
    }
    for text in [
        "No HIGH findings.",
        "no HIGH or MED",
        "0 HIGH, 2 MED",
        "VERDICT: PASS (HIGH 0, MED 2)",
        "HIGH: 0",
        "HIGH: none.",
        "HIGH/MED/LOW: none",
        "HIGH findings: 0",
        "There are zero HIGH findings.",
        "No findings of HIGH severity.",
        "> HIGH quoted from the brief",
        "```\nHIGH\n```",
        "a HIGHLIGHT of high value",
    ] {
        assert!(!names_high(text), "{text}");
    }
}

#[test]
fn a_high_in_the_text_refuses_a_pass() {
    let mut fixture = Fixture::new();
    let head = fixture.pull(1, &[("src/a.txt", "text\n")]);
    fixture.review(&head, "openai", "I rate this HIGH.\nVERDICT: PASS\n");
    let record = fixture.run(true).unwrap();
    assert_eq!(refusals(&record, 1), ["no-vote", "high"], "{record}");
}
