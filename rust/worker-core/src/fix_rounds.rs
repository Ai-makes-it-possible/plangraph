//! The one limit of writer repair rounds, shared by the native writer, the batch brief,
//! the batch step runner and the feeder start.

/// Repair rounds a writer may run after its first implementation and that implementation's
/// first review. A fourth repair request stops the run with `round_cap` and queues a replan.
pub const MAX_REPAIR_ROUNDS: u64 = 3;

/// Reviews a writer loop may hold: the review of the first implementation plus one per repair.
pub const MAX_REVIEW_ROUNDS: u64 = MAX_REPAIR_ROUNDS + 1;

/// Repair rounds of a run whose saved start record carries no `round_limit`: it was started
/// before the limit of three and keeps the limit it started under.
pub const PRIOR_REPAIR_ROUNDS: u64 = 8;

/// Repair limit a run follows: the one its start record carries, else the earlier one.
pub const fn repair_limit(round_limit: Option<u64>) -> u64 {
    match round_limit {
        Some(limit) => limit,
        None => PRIOR_REPAIR_ROUNDS,
    }
}

/// Reviews a run may hold under its repair limit (the earlier limit counted reviews).
pub const fn review_limit(round_limit: Option<u64>) -> u64 {
    match round_limit {
        Some(limit) => limit + 1,
        None => PRIOR_REPAIR_ROUNDS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_review_is_not_a_repair_round() {
        assert_eq!(MAX_REPAIR_ROUNDS, 3);
        assert_eq!(MAX_REVIEW_ROUNDS, MAX_REPAIR_ROUNDS + 1);
    }

    #[test]
    fn a_run_without_the_field_keeps_the_earlier_limit() {
        assert_eq!(repair_limit(None), PRIOR_REPAIR_ROUNDS);
        assert_eq!(review_limit(None), PRIOR_REPAIR_ROUNDS);
        assert_eq!(repair_limit(Some(MAX_REPAIR_ROUNDS)), MAX_REPAIR_ROUNDS);
        assert_eq!(review_limit(Some(MAX_REPAIR_ROUNDS)), MAX_REVIEW_ROUNDS);
    }
}
