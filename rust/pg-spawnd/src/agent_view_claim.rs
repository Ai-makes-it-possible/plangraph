//! Match processes to records by session or verified process identity.
use crate::agent_view_liveness::Life;
use crate::agent_view_processes::{Running, Scan};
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
            .filter(|id| !id.trim().is_empty())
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

    /// Use the scan when the roster could not decide the liveness of the job's worker.
    pub(super) fn claude_life(&self, roster: Life, scan: Option<&Scan>, terminal: bool) -> Life {
        if roster != Life::Unknown {
            // A process can resume the same session after the roster's worker has died.
            return roster;
        }
        if let Some(scan) = scan {
            let mut claude = scan.agents.iter().filter(|agent| agent.program == "claude");
            if claude
                .clone()
                .any(|agent| self.by_pid(agent) || self.by_session(agent))
            {
                return Life::Alive;
            }
            // A complete process listing can still contain an unidentified Claude session.
            if scan.incomplete.is_none()
                && claude.all(|agent| self.session.is_some() && agent.session.is_some())
            {
                return Life::Dead;
            }
        }
        if terminal {
            Life::Dead
        } else {
            Life::Unknown
        }
    }
}
