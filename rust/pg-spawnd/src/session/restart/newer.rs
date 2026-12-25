//! Which session of a role is older. An older one does not hold back the successor that a
//! ready handoff names, and nothing here stops it.

use super::lifecycle::{counter_of, in_role, launch_spec, session_id, started_at, Host};
use serde_json::Value;
use std::path::Path;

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

/// A live session of the role that owns it in place of a successor of `own`: any live one
/// that is not `own` and not older.
pub(super) fn blocking<'a>(
    host: &dyn Host,
    rows: &'a [Value],
    state: &Path,
    role: &str,
    own: &Value,
) -> Option<&'a Value> {
    let record = launch_spec(state, role).and_then(|s| s["session_id"].as_str().map(str::to_owned));
    let record = record.as_deref();
    rows.iter().find(|row| {
        session_id(row) != session_id(own)
            && in_role(row, role, record)
            && !older(row, own, role, record)
            && host.live(row)
    })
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
