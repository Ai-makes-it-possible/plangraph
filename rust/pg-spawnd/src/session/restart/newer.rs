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
