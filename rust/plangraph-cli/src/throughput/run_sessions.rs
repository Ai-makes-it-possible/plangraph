//! Read the private controller inbox and admit sessions of the configured repository.
use super::{
    runs::{Inputs, NativeSessions},
    sources::{Source, State},
    Arrival, Env,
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
    pub(super) unresolved_native: Vec<Observation>,
    pub unknown: usize,
    pub skipped: u64,
    pub coverage: BTreeMap<String, Coverage>,
    pub former_unverified: usize,
    pub other_repository: usize,
}

/// Derive the same session tags as the inventory collector for native runs.
pub(super) fn session_tags(run: &Value) -> impl Iterator<Item = String> + '_ {
    ["session_id", "sessionId", "run_id"]
        .into_iter()
        .filter_map(|key| run[key].as_str().map(harness::session_tag))
}

/// Read the inventory snapshot using the command's resolved home and the collection clock.
pub(super) fn load(inputs: &mut Inputs, home: &Path, env: &Env, repo: &str, now: i64) -> Source {
    let name = harness::SOURCE;
    let inbox = match Inbox::load(&home.join(harness::INBOX)) {
        Ok(inbox) => inbox,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Source::new(name, State::Empty);
        }
        Err(_) => return Source::new(name, State::Unreadable),
    };
    let stale = !(now.saturating_sub(900)..=now).contains(&inbox.updated);
    let former = former_repositories(env, repo, &inbox);
    let sessions = select(inbox, &inputs.native_sessions, repo, &former, now);
    let latest = sessions
        .rows
        .iter()
        .filter_map(|row| row.session.last)
        .max();
    let mut source = if stale {
        Source::new(name, State::Stale)
    } else if latest.is_none() {
        Source::new(name, State::Empty)
    } else {
        Source::new(name, State::Ok)
    };
    source.last = latest;
    inputs.sessions = Some(sessions);
    source
}

/// Verify only former names for which the inbox holds a candidate, keeping lookup errors distinct.
fn former_repositories(env: &Env, repo: &str, inbox: &Inbox) -> BTreeMap<String, Option<bool>> {
    use crate::{
        ci_watch::github::same_repository, keeper_policy::merged_pr_batch::resolve_repository,
    };
    let candidates: BTreeSet<_> = inbox
        .rows
        .values()
        .filter_map(|row| row.session.repository.as_deref())
        .collect();
    env.get(super::repository_move::FORMER)
        .into_iter()
        .flat_map(|names| super::repository_move::former_names(names))
        .filter(|old| !same_repository(old, repo))
        .filter_map(|old| {
            let tag = harness::repository_tag("github.com", old)?;
            candidates.contains(tag.as_str()).then(|| {
                let verified = resolve_repository(Path::new("gh"), old)
                    .ok()
                    .map(|name| same_repository(&name, repo));
                (tag, verified)
            })
        })
        .collect()
}

/// Admit attributable observations, including native matches that may supply missing usage.
fn select(
    inbox: Inbox,
    native: &NativeSessions,
    repo: &str,
    former: &BTreeMap<String, Option<bool>>,
    now: i64,
) -> Sessions {
    let repository = harness::repository_tag("github.com", repo);
    let mut sessions = Sessions {
        coverage: inbox.hosts,
        ..Sessions::default()
    };
    for coverage in sessions.coverage.values() {
        sessions.skipped = sessions.skipped.saturating_add(coverage.skipped_lines);
    }
    for (id, row) in inbox.rows {
        if !(0..=now).contains(&row.observed)
            || row
                .session
                .last
                .is_some_and(|last| !(0..=now).contains(&last))
        {
            continue;
        }
        match row.session.repository.as_deref() {
            Some(tag)
                if Some(tag) == repository.as_deref() || former.get(tag) == Some(&Some(true)) =>
            {
                sessions.rows.push(row);
            }
            None if row.session.tokens.is_some()
                && native
                    .get(&id)
                    .is_some_and(|evidence| evidence.time && !evidence.usage) =>
            {
                sessions.unresolved_native.push(row);
            }
            None if native
                .get(&id)
                .is_some_and(|evidence| evidence.time || evidence.usage) => {}
            None => sessions.unknown += 1,
            Some(tag) if former.get(tag) == Some(&None) => sessions.former_unverified += 1,
            Some(_) => sessions.other_repository += 1,
        }
    }
    sessions
}

/// Match unresolved token evidence to a native acceptance for this repository's landed history.
pub(super) fn storage_rows<'a>(
    db: &rusqlite::Connection,
    repo: &str,
    inputs: &'a Inputs,
    (arrivals, trains): (&[Arrival], &[Arrival]),
) -> rusqlite::Result<(Vec<&'a Observation>, usize)> {
    let Some(sessions) = &inputs.sessions else {
        return Ok((Vec::new(), 0));
    };
    let mut rows: Vec<_> = sessions.rows.iter().collect();
    if sessions.unresolved_native.is_empty() {
        return Ok((rows, sessions.unknown));
    }
    let accepted = arrivals
        .iter()
        .chain(trains)
        .flat_map(|arrival| inputs.accepted_parts(arrival))
        .flat_map(|(_, part)| part.sessions)
        .collect::<BTreeSet<_>>();
    let mut already_bound = db.prepare(
        "SELECT EXISTS(SELECT 1 FROM throughput_harness_session WHERE repo=?1 AND session_id=?2)",
    )?;
    let mut unknown = sessions.unknown;
    for row in &sessions.unresolved_native {
        let id = &row.session.id;
        if accepted.contains(id)
            || already_bound.query_row(rusqlite::params![repo, id], |row| row.get(0))?
        {
            rows.push(row);
        } else {
            unknown += 1;
        }
    }
    Ok((rows, unknown))
}

/// Persist ingestion gaps and run-record errors alongside the source's availability.
pub(super) fn store_coverage(
    db: &rusqlite::Connection,
    repo: &str,
    inputs: &Inputs,
    unknown: usize,
) -> rusqlite::Result<()> {
    use rusqlite::params;
    if let Some(sessions) = &inputs.sessions {
        let coverage = serde_json::to_string(&sessions.coverage)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        db.execute(
            "INSERT INTO throughput_harness_coverage VALUES(?1,?2,?3,?4)
             ON CONFLICT DO UPDATE SET unknown=excluded.unknown,skipped=excluded.skipped,gaps=excluded.gaps",
            params![repo, unknown, sessions.skipped.min(i64::MAX as u64), coverage],
        )?;
    } else {
        db.execute(
            "INSERT OR IGNORE INTO throughput_harness_coverage VALUES(?1,NULL,NULL,NULL)",
            [repo],
        )?;
    }
    db.execute(
        "INSERT INTO throughput_harness_diagnostics VALUES(?1,?2,?3,?4)
         ON CONFLICT DO UPDATE SET former_unverified=coalesce(excluded.former_unverified,former_unverified),
             other_repository=coalesce(excluded.other_repository,other_repository),run_errors=excluded.run_errors",
        params![repo, inputs.sessions.as_ref().map(|s| s.former_unverified),
            inputs.sessions.as_ref().map(|s| s.other_repository), inputs.record_errors],
    )?;
    Ok(())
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
        let sessions = select(
            inbox,
            &NativeSessions::from([(id, Default::default())]),
            "fixture/repo",
            &BTreeMap::new(),
            4,
        );
        assert_eq!(sessions.rows.len(), 2);
        let obs = sessions
            .rows
            .iter()
            .find(|obs| obs.session.id == other)
            .unwrap();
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
        let source = load(&mut inputs, home.path(), &Env::new(), "fixture/repo", 1);
        assert_eq!(source.state, State::Unreadable);
        assert!(inputs.sessions.is_none());
    }

    /// Future timestamps cannot make an inbox fresh, and quiet days can have readable coverage.
    #[test]
    fn telemetry_sessions_uses_inbox_clock_and_rejects_future_events() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(harness::INBOX);
        let mut inputs = Inputs::default();
        let now = 100_000;
        let host = |at| {
            json!({
                "host":"fixture-node","readable":true,
                (harness::SOURCE): Page {
                    records: vec![Session {
                        id: harness::session_tag("fixture writer"),
                        repository: harness::repository_tag("github.com", "fixture/repo"),
                        last: Some(at), ..Session::default()
                    }],
                    coverage: Coverage { complete: true, ..Coverage::default() }
                }
            })
        };
        Inbox::record(&path, &[host(3)], now).unwrap();
        let source = load(&mut inputs, home.path(), &Env::new(), "fixture/repo", now);
        assert_eq!((source.state, source.last), (State::Ok, Some(3)));
        Inbox::record(&path, &[host(now + 1)], now + 1).unwrap();
        let source = load(&mut inputs, home.path(), &Env::new(), "fixture/repo", now);
        assert_eq!((source.state, source.last), (State::Stale, None));
    }

    /// Incomplete repository evidence is distinct from a known mismatch and native coverage.
    #[test]
    fn telemetry_sessions_tracks_repository_coverage_without_counting_native_matches() {
        let mut inbox = Inbox::default();
        let ids = [
            "fixture accepted",
            "fixture unverified",
            "fixture other",
            "fixture native",
        ];
        for (id, repository) in ids.into_iter().zip([
            Some("old/repo"),
            Some("uncertain/repo"),
            Some("other/repo"),
            None,
        ]) {
            let id = harness::session_tag(id);
            inbox.receive(
                "fixture-node",
                true,
                Some(Page {
                    records: vec![Session {
                        id,
                        repository: repository
                            .and_then(|repo| harness::repository_tag("github.com", repo)),
                        ..Session::default()
                    }],
                    ..Page::default()
                }),
                1,
            );
        }
        let tags = [
            (
                harness::repository_tag("github.com", "old/repo").unwrap(),
                Some(true),
            ),
            (
                harness::repository_tag("github.com", "uncertain/repo").unwrap(),
                None,
            ),
            (
                harness::repository_tag("github.com", "other/repo").unwrap(),
                Some(false),
            ),
        ]
        .into();
        let native = NativeSessions::from([(
            harness::session_tag("fixture native"),
            super::super::runs::NativeEvidence {
                time: true,
                usage: true,
            },
        )]);
        let selected = select(inbox, &native, "fixture/repo", &tags, 2);
        assert_eq!(selected.rows.len(), 1);
        assert_eq!(
            (
                selected.unknown,
                selected.former_unverified,
                selected.other_repository
            ),
            (0, 1, 1)
        );
    }
}
