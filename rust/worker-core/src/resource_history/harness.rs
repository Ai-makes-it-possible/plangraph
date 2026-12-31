//! The allowlisted session summary carried by the fleet inventory.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, BufReader},
    path::Path,
    time::Duration,
};

/// Token counters retain the categories reported by each harness.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct Tokens {
    pub input: u64,
    pub cached_input: u64,
    pub cache_creation: u64,
    pub output: u64,
    pub reasoning: u64,
    pub total: u64,
}

/// Identifiers and measurements only, with no local transcript or checkout path.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Session {
    pub id: String,
    pub started: Option<i64>,
    pub last: Option<i64>,
    pub ended: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude: bool,
    pub repository: Option<String>,
    #[serde(default)]
    pub skipped_lines: u64,
    pub model: Option<String>,
    pub branch: Option<String>,
    pub item: Option<String>,
    pub role: Option<String>,
    pub tokens: Option<Tokens>,
}

impl Session {
    /// Return the final observation time once Codex has ended or Claude has been idle an hour.
    pub fn closed_at(&self, now: i64) -> Option<i64> {
        let last = self.last.filter(|last| (0..=now).contains(last))?;
        (self.ended.is_some_and(|end| (0..=last).contains(&end))
            || self.claude && now - last >= super::HOUR)
            .then_some(last)
    }
}

pub const MAX_RECORDS: usize = 256;
pub const INVENTORY: &str = ".local/state/plangraph/agents-view.json";
pub const INBOX: &str = ".local/state/plangraph/agents-harness-inbox.json";
pub const RETAIN: i64 = 7 * super::DAY;
pub const SOURCE: &str = "harness_sessions";

/// Coverage of one host's latest scan and bounded delivery.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Coverage {
    pub complete: bool,
    pub skipped_lines: u64,
    pub scan_errors: u64,
    pub backlog: usize,
    pub reason: Option<String>,
}

/// One bounded reply from a host to its collector.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Page {
    pub records: Vec<Session>,
    #[serde(flatten)]
    pub coverage: Coverage,
}

impl Page {
    /// Read only valid and bounded rows, counting rejected upstream entries.
    pub fn read(value: &Value) -> Option<Self> {
        let mut coverage = Coverage::deserialize(value).ok()?;
        let supplied = value["records"].as_array()?;
        let records: Vec<_> = supplied
            .iter()
            .take(MAX_RECORDS)
            .filter_map(project)
            .collect();
        let rejected = supplied.len() - records.len();
        coverage.scan_errors = coverage.scan_errors.saturating_add(rejected as u64);
        coverage.complete &= rejected == 0
            && coverage.skipped_lines == 0
            && coverage.scan_errors == 0
            && coverage.backlog == 0;
        coverage.reason = coverage.reason.filter(|reason| {
            matches!(
                reason.as_str(),
                "missing"
                    | "denied"
                    | "invalid"
                    | "timeout"
                    | "unreadable"
                    | "scan_incomplete"
                    | "checkpoint_unavailable"
                    | "roles_unavailable"
            )
        });
        Some(Self { records, coverage })
    }
}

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
        Ok(serde_json::from_reader(BufReader::new(file))?)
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
            let mut writer_seen = session.role.as_deref().is_some_and(writer_role);
            if let Some(stored) = self.rows.get(&session.id) {
                if now < stored.observed {
                    continue;
                }
                session.tokens = best_tokens(session.tokens, stored.session.tokens);
                session.repository = session
                    .repository
                    .or_else(|| stored.session.repository.clone());
                writer_seen |= stored.writer_seen;
            }
            self.rows.insert(
                session.id.clone(),
                Observation {
                    host: host.into(),
                    observed: now,
                    session,
                    writer_seen,
                },
            );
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
        let mut inbox = match Self::load(path) {
            Ok(inbox) => inbox,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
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
        inbox
            .rows
            .retain(|_, row| row.observed >= inbox.updated - RETAIN);
        atomic_write_private(path, &serde_json::to_vec(&inbox)?)
    }
}

/// Prefer cumulative usage and preserve measurements when later metadata lacks usage.
pub fn best_tokens(latest: Option<Tokens>, previous: Option<Tokens>) -> Option<Tokens> {
    if latest.map(|tokens| tokens.total) >= previous.map(|tokens| tokens.total) {
        latest
    } else {
        previous
    }
}

/// Join harness and native run records without publishing raw session identifiers.
pub fn session_tag(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))[..16].to_owned()
}

/// Match a hosted checkout to a configured forge repository without exporting its URL.
pub fn repository_tag(host: &str, name: &str) -> Option<String> {
    let (owner, repo) = name.split_once('/')?;
    [owner, repo]
        .into_iter()
        .all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        .then(|| {
            session_tag(&format!(
                "{}:{}",
                host.to_ascii_lowercase(),
                name.to_ascii_lowercase()
            ))
        })
}

/// Only a known writing role counts toward writer telemetry.
pub fn writer_role(role: &str) -> bool {
    matches!(role, "implement" | "fix" | "writer")
}

/// Accept only bounded identifiers and scalar counters at the remote inventory boundary.
pub fn project(value: &serde_json::Value) -> Option<Session> {
    sanitize(Session::deserialize(value).ok()?)
}

/// Normalize a summary produced by the local reader or decoded from a remote reply.
pub fn sanitize(mut row: Session) -> Option<Session> {
    let digest = |text: &str| text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !digest(&row.id) {
        return None;
    }
    let identifier = |text: &str, extra: &[u8]| {
        !text.is_empty()
            && text.len() <= 160
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
    };
    row.repository = row.repository.filter(|tag| digest(tag));
    row.started = row.started.filter(|at| *at >= 0);
    row.last = row.last.filter(|at| *at >= row.started.unwrap_or_default());
    row.ended = row
        .ended
        .filter(|at| row.last.is_some_and(|last| (0..=last).contains(at)));
    row.model = row.model.filter(|text| identifier(text, b"._-"));
    row.branch = row.branch.filter(|text| {
        text.strip_prefix("codex/batch-")
            .is_some_and(|name| identifier(name, b"._-/"))
    });
    row.item = row
        .item
        .filter(|text| crate::run::record::valid_item_key(text));
    row.role = row.role.filter(|role| {
        matches!(
            role.as_str(),
            "implement"
                | "fix"
                | "writer"
                | "review"
                | "coordinator"
                | "orchestrate"
                | "research"
                | "plan"
                | "judge"
                | "unknown"
        )
    });
    Some(row)
}
