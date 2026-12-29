//! Landing checks run side by side, at most four, and a young answer for the same head is used
//! again. A HIGH counts wherever a review writes it.
use super::{
    checks::side_by_side,
    tests::fixture::{refusals, Fixture},
    votes::names_high,
};
use pg_worker_core::git_test_support;
use std::{
    collections::HashSet,
    sync::{atomic::Ordering, Condvar, Mutex},
    time::Duration,
};

#[test]
fn checks_run_side_by_side_and_at_most_four() {
    // Running now, most at once, and the threads used. A check waits until four were in flight,
    // so no timing decides the counts; the limit only ends a run that never gets there.
    let seen = Mutex::new((0, 0, HashSet::new()));
    let arrived = Condvar::new();
    let items: Vec<u64> = (0..12).collect();
    let results = side_by_side(&items, |item| {
        let mut now = seen.lock().unwrap();
        now.0 += 1;
        now.1 = now.1.max(now.0);
        now.2.insert(std::thread::current().id());
        arrived.notify_all();
        let limit = Duration::from_secs(20);
        let (mut now, _) = arrived
            .wait_timeout_while(now, limit, |now| now.1 < 4)
            .unwrap();
        now.0 -= 1;
        item * 2
    });
    assert_eq!(results, (0..12).map(|item| item * 2).collect::<Vec<_>>());
    let (_, most, threads) = seen.into_inner().unwrap();
    assert_eq!((most, threads.len()), (4, 4));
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
    let calls = |fixture: &mut Fixture, now, act| {
        fixture.now = now;
        let before = fixture.python_calls.load(Ordering::SeqCst);
        let record = fixture
            .run_selected(act, super::handover::Selection::Pull(2), false)
            .unwrap();
        assert!(refusals(&record, 1).is_empty(), "{record}");
        fixture.python_calls.load(Ordering::SeqCst) - before
    };
    let first = calls(&mut fixture, 1_000, true);
    // A shadow tick can reuse the act tick's cached check without updating the cache.
    let again = calls(&mut fixture, 1_000 + 1_799, false);
    let later = calls(&mut fixture, 1_000 + 1_800, false);
    // The keeper's family names are asked each tick; the writers of the head are not.
    assert!(again < first, "{first} {again}");
    assert_eq!(later, first);
    // The checkout moves: a young answer of the old source is not used.
    let moved = git_test_support::command(&fixture.checkout())
        .args([
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture.invalid",
        ])
        .args(["commit", "--allow-empty", "-qm", "deploy"])
        .status()
        .unwrap();
    assert!(moved.success());
    assert_eq!(calls(&mut fixture, 1_000 + 1_801, false), first);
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

#[test]
fn a_line_that_only_says_there_is_no_finding_is_none_on_the_tick() {
    let pass = |line: &str| format!("{line}\nVERDICT: PASS\n");
    let changes = |lines: &str| format!("{lines}\nVERDICT: REQUEST_CHANGES\n");
    let (none, high) = (&[][..], &["no-vote", "high"][..]);
    let cases = [
        (pass("HIGH: none"), none),
        (pass("**HIGH**: 0"), none),
        (pass("- HIGH findings: 0."), none),
        (pass("HIGH-free"), none),
        (pass("HIGH: 0, MED: 0"), none),
        (pass("HIGH: none of the callers check it"), high),
        (pass("HIGH: zero-length input crashes it"), high),
        (pass("HIGH: none, but the token is printed"), high),
        // A request for changes that names no finding is no vote.
        (changes("HIGH: none\nMED: 0"), &["no-vote"][..]),
        (changes("HIGH: none\nMED: the log is lost"), none),
    ];
    let mut fixture = Fixture::new();
    for (number, (answer, _)) in (1..).zip(&cases) {
        let path = format!("src/{number}.txt");
        let head = fixture.pull(number, &[(&path, "text\n")]);
        fixture.review(&head, "openai", answer);
    }
    let record = fixture.run(false).unwrap();
    for (number, (answer, expected)) in (1..).zip(&cases) {
        // Past the second entry a head without another refusal is held for the pace.
        let mut found = refusals(&record, number);
        found.retain(|refusal| *refusal != "pace");
        assert_eq!(found, *expected, "{answer}: {record}");
    }
}
