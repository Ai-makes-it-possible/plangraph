//! Merge fleet pages into the private controller inbox.
use super::{best_tokens, writer_role, Coverage, Page, Session, RETAIN, SOURCE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{self, BufReader},
    path::Path,
    time::Duration,
};

/// A private summary with its controller receipt time, independent of harness timestamps.
#[derive(Debug, Deserialize, Serialize)]
pub struct Observation {
    pub host: String,
    pub observed: i64,
    pub session: Session,
    #[serde(default)]
    pub writer_seen: bool,
}

/// The last observations of the hosts and all recent pages, including between throughput ticks.
#[derive(Default, Deserialize, Serialize)]
pub struct Inbox {
    pub hosts: BTreeMap<String, Coverage>,
    pub rows: BTreeMap<String, Observation>,
    pub updated: i64,
}

impl Inbox {
    /// Read the private controller snapshot.
    pub fn load(path: &Path) -> io::Result<Self> {
        let file = crate::run::record_file::open_record(path)?;
        let mut inbox: Self = serde_json::from_reader(BufReader::new(file))?;
        for row in inbox.rows.values_mut() {
            row.session.normalize_identifiers();
        }
        Ok(inbox)
    }

    /// Merge a bounded page and record unavailable or partial host coverage.
    pub fn receive(&mut self, host: &str, readable: bool, page: Option<Page>, now: i64) {
        let current = now >= self.updated;
        let Some(mut page) = page else {
            if current {
                self.hosts.insert(
                    host.into(),
                    Coverage {
                        reason: Some("missing_page".into()),
                        ..Coverage::default()
                    },
                );
            }
            return;
        };
        if !readable {
            page.coverage.complete = false;
            page.coverage
                .reason
                .get_or_insert_with(|| "host_unreadable".into());
        }
        if current {
            self.hosts.insert(host.into(), page.coverage);
        }
        for mut session in page.records {
            session.normalize_identifiers();
            session.ended = session.closed_at(now);
            let writer_seen =
                session.writer_seen || session.role.as_deref().is_some_and(writer_role);
            let row = Observation {
                host: host.into(),
                observed: now,
                session,
                writer_seen,
            };
            match self.rows.entry(row.session.id.clone()) {
                std::collections::btree_map::Entry::Occupied(mut stored) => {
                    stored.get_mut().merge(row)
                }
                std::collections::btree_map::Entry::Vacant(stored) => {
                    stored.insert(row);
                }
            }
        }
    }

    /// Atomically accumulate pages before the next inventory can overwrite their wire copies.
    pub fn record(path: &Path, hosts: &[Value], now: i64) -> io::Result<()> {
        use crate::run::record_io::{atomic_write_private, ensure_private_dir};
        let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        ensure_private_dir(folder)?;
        let _lock =
            crate::lockfile::lock_private(&path.with_extension("lock"), Duration::from_millis(100))
                .map_err(io::Error::other)?;
        let (mut inbox, rebuilt) = match Self::load(path) {
            Ok(inbox) => (inbox, false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::default(), false),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) =>
            {
                (Self::default(), true)
            }
            Err(error) => return Err(error),
        };
        if now >= inbox.updated {
            inbox.hosts.clear();
            inbox.updated = now;
        }
        for host in hosts {
            if let Some(name) = host["host"].as_str() {
                inbox.receive(
                    name,
                    host["readable"] == true,
                    Page::read(&host[SOURCE]),
                    now,
                );
            }
        }
        if rebuilt {
            for coverage in inbox.hosts.values_mut() {
                coverage.complete = false;
                coverage.reason = Some("inbox_rebuilt".into());
            }
        }
        inbox
            .rows
            .retain(|_, row| row.observed >= inbox.updated - RETAIN);
        atomic_write_private(path, &serde_json::to_vec(&inbox)?)
    }
}

impl Observation {
    /// Merge role evidence independently of the host and timestamps of the winning transcript.
    fn merge(&mut self, mut candidate: Self) {
        let rank = |row: &Self| (row.session.evidence(), row.observed);
        if rank(&candidate) > rank(self)
            || rank(&candidate) == rank(self) && candidate.host < self.host
        {
            std::mem::swap(self, &mut candidate);
        }
        let recorded = self.session.role_at.is_some() || candidate.session.role_at.is_some();
        let writer_seen = [&*self, &candidate]
            .into_iter()
            .any(|row| row.writer_seen && (!recorded || row.session.role_at.is_some()));
        self.writer_seen = writer_seen;
        self.session.writer_seen = writer_seen && recorded;
        let newer_role = candidate.session.role_at > self.session.role_at;
        if newer_role {
            self.session.role = candidate.session.role;
            self.session.role_at = candidate.session.role_at;
        }
        if self.session.item.is_none() || newer_role && candidate.session.item.is_some() {
            self.session.item = candidate.session.item;
        }
        self.session.repository = self
            .session
            .repository
            .take()
            .or(candidate.session.repository);
        let tokens = best_tokens(self.session.tokens, candidate.session.tokens);
        if tokens != self.session.tokens {
            self.session.tokens = tokens;
            self.session.model = candidate.session.model;
        }
    }
}
