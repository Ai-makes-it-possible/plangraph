//! The one limit of a wait on a service, and the one reading made when it is reached.
use std::{
    ops::ControlFlow,
    thread,
    time::{Duration, Instant},
};

const SETTLE_LIMIT: Duration = Duration::from_secs(120);
pub(super) const QUERY_LIMIT: Duration = Duration::from_secs(45);
/// What all queries of the last reading may take together.
const LAST_READING: Duration = Duration::from_secs(5);

/// One deadline, shared by every wait made under it, and then one end for the last reading.
pub(super) struct Limit {
    deadline: Instant,
    last: Option<Instant>,
}

impl Limit {
    pub(super) fn new() -> Self {
        Self {
            deadline: Instant::now() + SETTLE_LIMIT,
            last: None,
        }
    }

    /// Where a call made under this limit has to end.
    pub(super) fn end(&self) -> Instant {
        self.last.unwrap_or(self.deadline)
    }
}

/// What a call that has to end at `end` may take now: nothing once that is reached.
pub(super) fn rest(end: Instant) -> Duration {
    end.saturating_duration_since(Instant::now())
        .min(QUERY_LIMIT)
}

/// Read until an answer is final or the deadline is reached, then read once more; that answer is
/// final. `read` gets where its queries have to end.
pub(super) fn wait<T>(limit: &mut Limit, mut read: impl FnMut(Instant) -> ControlFlow<T, T>) -> T {
    while limit.last.is_none() && Instant::now() < limit.deadline {
        if let ControlFlow::Break(answer) = read(limit.deadline) {
            return answer;
        }
        let left = limit.deadline.saturating_duration_since(Instant::now());
        thread::sleep(left.min(Duration::from_secs(1)));
    }
    let end = *limit
        .last
        .get_or_insert_with(|| Instant::now() + LAST_READING);
    match read(end) {
        ControlFlow::Break(answer) | ControlFlow::Continue(answer) => answer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deadline_is_followed_by_one_last_reading_for_every_wait_under_it() {
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut limit = Limit {
            deadline,
            last: None,
        };
        let mut ends = Vec::new();
        let mut read = |end: Instant| {
            ends.push(end);
            thread::sleep(rest(end).min(Duration::from_millis(500)));
            ControlFlow::<(), ()>::Continue(())
        };
        wait(&mut limit, &mut read);
        wait(&mut limit, &mut read);
        let last = limit.end();
        assert_eq!(ends, [deadline, last, last]);
        assert!(last <= Instant::now() + LAST_READING);
        assert!(last > deadline);
    }
}
