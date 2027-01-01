//! The one limit of writer repair rounds, shared by the native writer, the batch brief,
//! the batch step runner and the feeder start.

/// Repair rounds a writer may run after its first implementation and that implementation's
/// first review. A fourth repair request stops the run with `round_cap` and queues a replan.
pub const MAX_REPAIR_ROUNDS: u64 = 3;

/// Reviews a writer loop may hold: the review of the first implementation plus one per repair.
pub const MAX_REVIEW_ROUNDS: u64 = MAX_REPAIR_ROUNDS + 1;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_review_is_not_a_repair_round() {
        assert_eq!(MAX_REPAIR_ROUNDS, 3);
        assert_eq!(MAX_REVIEW_ROUNDS, MAX_REPAIR_ROUNDS + 1);
    }
}
