//! Match processes to records by session or verified process identity.
use crate::agent_view_processes::Running;
use serde_json::Value;

/// What a record says of the processes that are it.
pub(super) struct Claim {
    /// Its row; a record that is over has none.
    pub(super) row: Option<usize>,
    pids: Vec<(u32, u64)>,
    session: Option<String>,
}
impl Claim {
    /// The identities that join a record to a scanned process.
    pub(super) fn of(record: &Value, row: Option<usize>) -> Self {
        let pids = [
            (&record["proc"], "pid", "start_time"),
            (record, "pid", "pid_start"),
            (record, "supervisor_pid", "supervisor_pid_start"),
            (&record["external_child"], "pid", "start"),
        ]
        .into_iter()
        .filter_map(|(at, pid, start)| {
            Some((u32::try_from(at[pid].as_u64()?).ok()?, at[start].as_u64()?))
        })
        .collect();
        let session = record["session_id"]
            .as_str()
            .or_else(|| record["sessionId"].as_str())
            .map(str::to_owned);
        Self { row, pids, session }
    }

    /// Whether a process or one of its wrappers has this recorded identity.
    pub(super) fn by_pid(&self, process: &Running) -> bool {
        process.identities.iter().any(|one| self.pids.contains(one))
    }

    /// Whether the process runs the same Claude session.
    pub(super) fn by_session(&self, process: &Running) -> bool {
        process.session.is_some() && self.session == process.session
    }
}
