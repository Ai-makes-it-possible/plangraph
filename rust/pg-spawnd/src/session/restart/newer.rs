//! Which session of a role is older: one on another computer does not make a recycle wait.

use super::lifecycle::{counter_of, session_id, started_at};
use serde_json::Value;

/// Whether `row` is an older session of `role` than `than`. The session the role's launch
/// record names is never older. Else the lower `-NNNN` counter is older, and without two
/// different counters the earlier start. What cannot be compared is not older.
pub(super) fn older(row: &Value, than: &Value, role: &str, record: Option<&str>) -> bool {
    if record.is_some_and(|sid| sid == session_id(row)) {
        return false;
    }
    match (counter_of(row, role), counter_of(than, role)) {
        (Some(one), Some(other)) if one != other => one < other,
        _ => {
            let (one, other) = (started_at(row), started_at(than));
            one > 0.0 && one < other
        }
    }
}

/// A live peer wins over a ready card by a higher counter or a start after the card.
pub(super) fn after_ready(row: &Value, outgoing: &Value, role: &str, card_at: Option<f64>) -> bool {
    counter_of(row, role)
        .zip(counter_of(outgoing, role))
        .is_some_and(|(peer, outgoing)| peer > outgoing)
        || card_at
            .or_else(|| (started_at(outgoing) > 0.0).then(|| started_at(outgoing)))
            .is_some_and(|at| started_at(row) > at)
}

#[cfg(test)]
mod tests {
    use super::older;
    use serde_json::{json, Value};

    /// A roster row with this id, name and start time.
    fn row(id: &str, name: &str, started: f64) -> Value {
        json!({"sessionId": id, "name": name, "startedAt": started})
    }

    #[test]
    fn the_session_of_the_launch_record_is_never_older() {
        let (one, than) = (row("a", "build-0001", 1.0), row("b", "build-0002", 2.0));
        assert!(older(&one, &than, "build", None));
        assert!(older(&one, &than, "build", Some("b")));
        assert!(!older(&one, &than, "build", Some("a")));
    }

    #[test]
    fn the_counter_decides_before_the_start() {
        let low_but_later = row("a", "build-0001", 9.0);
        let high_but_earlier = row("b", "build-0002", 2.0);
        assert!(older(&low_but_later, &high_but_earlier, "build", None));
        assert!(!older(&high_but_earlier, &low_but_later, "build", None));
    }

    #[test]
    fn without_two_different_counters_the_earlier_start_is_older() {
        for (one, other) in [
            ("build", "build"),
            ("build-0001", "build-0001"),
            ("build", "build-0002"),
            ("build-0002", "build"),
        ] {
            let (early, late) = (row("a", one, 1.0), row("b", other, 2.0));
            assert!(older(&early, &late, "build", None), "{one} {other}");
            assert!(!older(&late, &early, "build", None), "{one} {other}");
            // A start that is not known cannot be compared.
            assert!(!older(&row("a", one, 0.0), &late, "build", None));
        }
    }
}
