//! Order sessions of the same role by generation and start time.

use super::lifecycle::{counter_of, in_role, launch_spec, read_json, session_id, started_at};
use serde_json::Value;
use std::path::Path;

/// The role and launch records against which both launch paths judge another session.
pub(super) struct RolePeers<'a> {
    role: &'a str,
    outgoing: &'a Value,
    current: Option<String>,
    committed: Option<String>,
}

impl<'a> RolePeers<'a> {
    /// Read both records so a pending launch cannot hide the committed owner.
    pub(super) fn read(state: &Path, role: &'a str, outgoing: &'a Value) -> Self {
        let id = |spec: Value| spec["session_id"].as_str().map(str::to_owned);
        Self {
            role,
            outgoing,
            current: launch_spec(state, role).and_then(id),
            committed: read_json(&state.join("launch").join(format!("{role}.json"))).and_then(id),
        }
    }

    /// Whether this row is another session of the role.
    pub(super) fn matches(&self, row: &Value) -> bool {
        let peer = session_id(row);
        peer != session_id(self.outgoing)
            && (in_role(row, self.role, self.current.as_deref())
                || self.committed.as_deref() == Some(peer))
    }

    /// Whether the peer is provably older and neither launch record names it.
    pub(super) fn is_older(&self, row: &Value) -> bool {
        !session_id(row).is_empty()
            && self.committed.as_deref() != Some(session_id(row))
            && older(row, self.outgoing, self.role, self.current.as_deref())
    }

    /// Find a remote owner before considering an older peer. Only the owner erases a retry.
    pub(super) fn remote<'b>(
        &self,
        rows: impl Iterator<Item = &'b Value>,
    ) -> Option<RemotePeer<'b>> {
        let mut older_peer = None;
        for row in rows.filter(|row| self.matches(row)) {
            if !self.is_older(row) {
                return Some(RemotePeer::Owner(row));
            }
            older_peer = Some(RemotePeer::Older(row));
        }
        older_peer
    }
}

/// A remote owner makes the role wait. An older remote peer can fail a launch attempt.
pub(super) enum RemotePeer<'a> {
    Owner(&'a Value),
    Older(&'a Value),
}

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
