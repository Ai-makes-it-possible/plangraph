use super::*;
use std::cell::Cell;

/// Run the wait against a Keeper that answers `after` this long, on a clock the pauses move.
fn waited(after: Option<u64>) -> (Result<(), String>, u64) {
    let now = Cell::new(0);
    let result = wait_for(
        "keeper-whoami",
        KEEPER_START,
        || Duration::from_secs(now.get()),
        |pause| now.set(now.get() + pause.as_secs()),
        |_| {
            after
                .filter(|after| now.get() >= *after)
                .map(drop)
                .ok_or_else(|| "keeper-whoami timed out".to_owned())
        },
    );
    (result, now.get())
}

#[test]
fn host_sync_waits_for_a_keeper_that_answers_after_thirty_seconds() {
    let (result, seconds) = waited(Some(30));
    assert_eq!((result, seconds), (Ok(()), 30));
}

#[test]
fn host_sync_fails_for_a_keeper_that_never_answers() {
    let (result, seconds) = waited(None);
    assert_eq!(result.unwrap_err(), "keeper-whoami timed out");
    assert_eq!(seconds, KEEPER_START.as_secs());
}

#[test]
fn a_slow_probe_gets_only_the_time_that_is_left() {
    let now = Cell::new(0);
    let mut budgets = Vec::new();
    let result: Result<(), String> = wait_for(
        "keeper-whoami",
        KEEPER_START,
        || Duration::from_secs(now.get()),
        |pause| now.set(now.get() + pause.as_secs()),
        |budget| {
            budgets.push(budget.as_secs());
            now.set(now.get() + budget.as_secs());
            Err("keeper-whoami timed out".to_owned())
        },
    );
    assert_eq!(result.unwrap_err(), "keeper-whoami timed out");
    assert_eq!((budgets, now.get()), (vec![30, 13], 45));
}

#[test]
fn an_answer_after_the_limit_is_no_success() {
    let now = Cell::new(0);
    let result = wait_for(
        "keeper-whoami",
        KEEPER_START,
        || Duration::from_secs(now.get()),
        |pause| now.set(now.get() + pause.as_secs()),
        |_| {
            now.set(now.get() + 46);
            Ok(())
        },
    );
    assert_eq!(result.unwrap_err(), "no answer within 45 s");
}
