//! Match process identities and resolve the evidence for each Claude job once.
use super::{folder, Found, Source};
use crate::agent_view_liveness::{ended, Life, Roster, Worker};
use crate::agent_view_processes::{Running, Scan};
use serde_json::Value;
use std::{fs, io, path::Path};

/// A spawner record's claim on a process or its wrapper.
pub(super) struct Claim {
    /// A record that is over has no row.
    pub(super) row: Option<usize>,
    pids: Vec<(u32, u64)>,
    session: Option<String>,
}

impl Claim {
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

    pub(super) fn by_pid(&self, process: &Running) -> bool {
        process.identities.iter().any(|one| self.pids.contains(one))
    }

    pub(super) fn by_session(&self, process: &Running) -> bool {
        process.session.is_some() && self.session == process.session
    }
}

/// Strongest first, so competing jobs of a single session give their row to the worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JobMatch {
    Worker(usize),
    Verified,
    Session(usize),
    Unknown,
    Omit,
}

impl JobMatch {
    fn priority(self) -> u8 {
        match self {
            Self::Worker(_) | Self::Verified => 0,
            Self::Session(_) => 1,
            Self::Unknown => 2,
            Self::Omit => 3,
        }
    }

    pub(super) fn life(self) -> Life {
        match self {
            Self::Worker(_) | Self::Verified | Self::Session(_) => Life::Alive,
            Self::Unknown => Life::Unknown,
            Self::Omit => Life::Dead,
        }
    }

    pub(super) fn process(self) -> Option<usize> {
        match self {
            Self::Worker(at) | Self::Session(at) => Some(at),
            _ => None,
        }
    }
}

pub(super) fn job_session(record: &Value) -> Option<&str> {
    record["sessionId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
}

pub(super) fn resolve_job(
    record: &Value,
    path: &Path,
    job: Option<&str>,
    roster: &Roster,
    scanned: Option<&io::Result<Scan>>,
) -> JobMatch {
    let scan = scanned.and_then(|result| result.as_ref().ok());
    let terminal = ended(record);
    let session = job_session(record);
    let roster_worker = roster.worker(job);
    let recorded = Worker::read(record).or_else(|| Worker::read(&record["proc"]));
    let worker = [roster_worker, recorded]
        .into_iter()
        .flatten()
        .find(|worker| worker.start.is_some())
        .or(roster_worker)
        .or(recorded);
    let associated = worker.or_else(|| {
        // Session-only roster evidence cannot establish which terminal job ran this worker.
        (!terminal)
            .then(|| roster.session_worker(session))
            .flatten()
    });

    let mut agents = scan
        .into_iter()
        .flat_map(|scan| scan.agents.iter().enumerate())
        .filter(|(_, process)| process.program == "claude");
    let exact = associated.and_then(|worker| {
        let start = worker.start?;
        agents.clone().find_map(|(at, process)| {
            process
                .agent_identities()
                .contains(&(worker.pid, start))
                .then_some(at)
        })
    });
    let by_session = if associated.is_none() {
        let mut matching = agents
            .by_ref()
            .filter(|(_, process)| session.is_some() && process.session.as_deref() == session);
        matching
            .next()
            .filter(|_| matching.next().is_none())
            .map(|(at, _)| at)
    } else {
        None
    };
    let worker_life = associated.map(|worker| {
        let life = scan.map_or_else(|| worker.life(), |scan| scan.worker_life(worker));
        // A PID outside the identified agents still needs command-line evidence.
        if scanned.is_some() && life == Life::Alive {
            Life::Unknown
        } else {
            life
        }
    });
    let predates_scan = scan.is_none_or(|scan| {
        fs::metadata(path)
            .and_then(|meta| meta.modified())
            .is_ok_and(|modified| modified < scan.started)
    });
    decide_job(
        exact,
        worker_life,
        by_session,
        terminal,
        predates_scan,
        worker.is_some(),
    )
}

fn decide_job(
    exact: Option<usize>,
    worker: Option<Life>,
    session: Option<usize>,
    terminal: bool,
    predates_scan: bool,
    recorded_worker: bool,
) -> JobMatch {
    match (
        exact,
        worker,
        session,
        terminal,
        predates_scan,
        recorded_worker,
    ) {
        (Some(at), _, _, _, _, true) => JobMatch::Worker(at),
        (Some(at), _, _, _, _, false) => JobMatch::Session(at),
        (_, Some(Life::Alive), _, _, _, _) => JobMatch::Verified,
        (_, _, _, true, _, _) | (_, Some(Life::Dead), _, _, true, true) => JobMatch::Omit,
        (_, None, Some(at), false, true, _) => JobMatch::Session(at),
        _ => JobMatch::Unknown,
    }
}

impl super::Inventory<'_> {
    pub(super) fn jobs(&mut self, home: &Path, scan: Option<&io::Result<Scan>>) {
        let mut jobs = Vec::new();
        for path in self.list("claude-jobs", &home.join(".claude/jobs")) {
            if fs::metadata(&path).is_ok_and(|m| !m.is_dir()) {
                continue;
            }
            let path = path.join("state.json");
            let Some(record) = self.read_record("claude-jobs", &path, true) else {
                continue;
            };
            self.job_sessions
                .extend(job_session(&record).map(str::to_owned));
            let matched = resolve_job(&record, &path, folder(&path), &self.roster, scan);
            if matched != JobMatch::Omit {
                jobs.push((
                    matched,
                    Found {
                        kind: Source::ClaudeJob,
                        life: matched.life(),
                        path,
                        record,
                    },
                ));
            }
        }
        jobs.sort_by(|(left, a), (right, b)| {
            (left.priority(), ended(&a.record), &a.path).cmp(&(
                right.priority(),
                ended(&b.record),
                &b.path,
            ))
        });
        for (matched, mut found) in jobs {
            let mut process = matched.process();
            if process.is_some_and(|at| self.job_processes.contains_key(&at)) {
                if ended(&found.record) {
                    continue;
                }
                found.life = Life::Unknown;
                process = None;
            }
            self.enter(found, process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decide_job, JobMatch, Life};
    use JobMatch::{Omit, Session, Unknown, Verified, Worker};

    #[test]
    fn claude_job_evidence_table() {
        for (case, exact, worker, session, terminal, old, recorded, expected) in [
            (
                "recorded worker beats a session",
                Some(2),
                Some(Life::Unknown),
                Some(1),
                false,
                true,
                true,
                Worker(2),
            ),
            (
                "unreadable probe leaves scanned worker usable",
                Some(2),
                Some(Life::Unknown),
                None,
                false,
                true,
                true,
                Worker(2),
            ),
            (
                "terminal record has its own living worker",
                Some(2),
                Some(Life::Unknown),
                None,
                true,
                true,
                true,
                Worker(2),
            ),
            (
                "roster by session only",
                Some(2),
                Some(Life::Unknown),
                None,
                false,
                true,
                false,
                Session(2),
            ),
            (
                "verified worker without a scan",
                None,
                Some(Life::Alive),
                None,
                true,
                true,
                true,
                Verified,
            ),
            (
                "proven exit",
                None,
                Some(Life::Dead),
                None,
                false,
                true,
                true,
                Omit,
            ),
            (
                "PID reused despite session match",
                None,
                Some(Life::Dead),
                Some(1),
                false,
                true,
                true,
                Omit,
            ),
            (
                "PID observation predates job",
                None,
                Some(Life::Dead),
                None,
                false,
                false,
                true,
                Unknown,
            ),
            (
                "missing start blocks session fallback",
                None,
                Some(Life::Unknown),
                Some(1),
                false,
                true,
                true,
                Unknown,
            ),
            (
                "worker is a helper or its command is unreadable",
                None,
                Some(Life::Unknown),
                None,
                false,
                true,
                true,
                Unknown,
            ),
            (
                "absence is inconclusive without a recorded worker",
                None,
                None,
                None,
                false,
                true,
                false,
                Unknown,
            ),
            (
                "an open job with a unique session match",
                None,
                None,
                Some(1),
                false,
                true,
                false,
                Session(1),
            ),
            (
                "a manual resume of a terminal job",
                None,
                None,
                Some(1),
                true,
                true,
                false,
                Omit,
            ),
            (
                "an unresolved terminal job",
                None,
                Some(Life::Unknown),
                None,
                true,
                true,
                true,
                Omit,
            ),
            (
                "a dead roster entry linked by session only",
                None,
                Some(Life::Dead),
                None,
                false,
                true,
                false,
                Unknown,
            ),
        ] {
            assert_eq!(
                decide_job(exact, worker, session, terminal, old, recorded),
                expected,
                "{case}"
            );
        }
    }
}
