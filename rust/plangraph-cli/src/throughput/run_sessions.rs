//! Read the private controller inbox and admit sessions of the configured repository.
use super::{
    runs::Inputs,
    sources::{Source, State},
    Env,
};
use pg_worker_core::resource_history::harness::{self, Coverage, Inbox, Observation};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Default)]
pub(super) struct Sessions {
    pub rows: Vec<Observation>,
    pub unknown: usize,
    pub skipped: u64,
    pub coverage: BTreeMap<String, Coverage>,
}

/// Derive the same session tags as the inventory collector for native runs.
pub(super) fn session_tags(run: &Value) -> impl Iterator<Item = String> + '_ {
    ["session_id", "sessionId", "run_id"]
        .into_iter()
        .filter_map(|key| run[key].as_str().map(harness::session_tag))
}

/// Read and diagnose the inbox on the same throughput tick that commits its sessions.
pub(super) fn load(inputs: &mut Inputs, env: &Env, repo: &str, now: i64) -> Source {
    let name = harness::SOURCE;
    let Some(home) = env.get("HOME").filter(|path| !path.is_empty()) else {
        return Source::new(name, State::NotSet);
    };
    let Ok(inbox) = Inbox::load(&Path::new(home).join(harness::INBOX)) else {
        return Source::new(name, State::Unreadable);
    };
    let stale = now.saturating_sub(inbox.updated) > 900;
    let sessions = select(inbox, &inputs.native_session_ids(), repo);
    let latest = sessions
        .rows
        .iter()
        .filter_map(|row| row.session.last)
        .max();
    let mut source = if sessions.coverage.is_empty()
        || sessions.coverage.values().any(|host| !host.complete)
        || sessions.unknown > 0
    {
        Source::new(name, State::Unreadable)
    } else if stale {
        Source::new(name, State::Stale)
    } else if latest.is_none() {
        Source::new(name, State::Empty)
    } else {
        Source::aged(name, latest, now, 86_400)
    };
    source.last = latest;
    inputs.sessions = Some(sessions);
    source
}

/// Keep the configured repository without counting duplicate native writer measurements.
fn select(inbox: Inbox, native: &BTreeSet<String>, repo: &str) -> Sessions {
    let repository = harness::repository_tag("github.com", repo);
    let mut sessions = Sessions {
        coverage: inbox.hosts,
        ..Sessions::default()
    };
    for coverage in sessions.coverage.values() {
        sessions.skipped = sessions.skipped.saturating_add(coverage.skipped_lines);
    }
    for (id, row) in inbox.rows {
        if row.session.repository.is_none() {
            sessions.unknown += 1;
        } else if row.session.repository == repository && !native.contains(&id) {
            sessions.rows.push(row);
        }
    }
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::resource_history::harness::{Page, Session};
    use serde_json::json;

    /// The ingress accumulates pages and de-duplicates a session across host replies and native runs.
    #[test]
    fn telemetry_sessions_deduplicate_native_and_remote_records() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(harness::INBOX);
        let id = harness::session_tag("fixture native");
        let other = harness::session_tag("fixture hand");
        let repo = harness::repository_tag("github.com", "Fixture/Repo");
        let host = |name, id, role| {
            json!({
                "host":name,"readable":true,
                (harness::SOURCE): Page {
                    records: vec![Session {
                        id, role: Some(role), repository: repo.clone(), started: Some(1),
                        last: Some(2), ended: Some(2), ..Session::default()
                    }],
                    coverage: Coverage { complete: true, ..Coverage::default() }
                }
            })
        };
        Inbox::record(&path, &[host("one", id.clone(), "implement".into())], 2).unwrap();
        Inbox::record(&path, &[host("one", other.clone(), "implement".into())], 3).unwrap();
        Inbox::record(&path, &[host("two", other.clone(), "review".into())], 4).unwrap();
        let inbox = Inbox::load(&path).unwrap();
        assert_eq!(inbox.rows.len(), 2);
        let sessions = select(inbox, &BTreeSet::from([id]), "fixture/repo");
        assert_eq!(sessions.rows.len(), 1);
        let obs = &sessions.rows[0];
        assert_eq!(obs.session.id, other);
        assert_eq!(obs.session.role.as_deref(), Some("review"));
        assert!(obs.writer_seen);
        assert_eq!(obs.host, "two");
        assert!(sessions.coverage["two"].complete);
    }

    /// A link is never an authorized private inbox, even when it points to valid JSON.
    #[cfg(unix)]
    #[test]
    fn telemetry_sessions_report_an_inbox_link_as_unreadable() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(harness::INBOX);
        let target = home.path().join("fixture-inbox.json");
        std::fs::write(&target, serde_json::to_vec(&Inbox::default()).unwrap()).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, path).unwrap();
        let mut inputs = Inputs::default();
        let env = Env::from([("HOME".into(), home.path().to_str().unwrap().into())]);
        let source = load(&mut inputs, &env, "fixture/repo", 1);
        assert_eq!(source.state, State::Unreadable);
        assert!(inputs.sessions.is_none());
    }
}
