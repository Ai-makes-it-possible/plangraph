//! Trusted launch records supply the session, checkout and single plan item.
use crate::push_grant::{host_file, valid_item, valid_session, Error};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const SESSIONS: &str = "/etc/plangraph/push-guard-sessions.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sessions {
    schema_version: u32,
    sessions: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    session_id: String,
    cwd: PathBuf,
    pub(super) item: String,
    expires_unix: u64,
}

impl Sessions {
    /// Load the fixed host session registry.
    pub(super) fn load() -> Result<Self, Error> {
        Self::parse(&host_file(Path::new(SESSIONS))?)
    }

    /// Validate a unique ID and a literal, single-item scope for every record.
    pub(super) fn parse(text: &str) -> Result<Self, Error> {
        let parsed: Self = toml::from_str(text).map_err(|_| Error::Unavailable)?;
        let mut seen = HashSet::new();
        if parsed.schema_version != 1
            || !parsed.sessions.iter().all(|record| {
                valid_session(&record.session_id)
                    && seen.insert(&record.session_id)
                    && record.cwd.is_absolute()
                    && valid_item(&record.item)
            })
        {
            return Err(Error::Unavailable);
        }
        drop(seen);
        Ok(parsed)
    }

    /// Resolve the trusted event ID against the event directory and resolved checkout.
    pub(super) fn binding(&self, session: &str, event_cwd: &Path, root: &Path) -> Option<&Record> {
        let event = event_cwd.canonicalize().ok()?;
        self.sessions.iter().find(|entry| {
            entry.session_id == session && entry.cwd == event && entry.cwd == root && entry.live()
        })
    }
}

impl Record {
    /// An expired record cannot authorize, including after a slow remote read.
    pub(super) fn live(&self) -> bool {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .is_ok_and(|now| now.as_secs() < self.expires_unix)
    }
}
