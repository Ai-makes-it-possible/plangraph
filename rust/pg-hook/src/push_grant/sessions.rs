//! Bind hook session IDs and workspaces to the owner and lane item routing names.

#[cfg(unix)]
use super::authority::trusted_toml;
use std::path::Path;
#[cfg(unix)]
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Sessions {
    schema_version: u32,
    sessions: Vec<Record>,
}

#[cfg(unix)]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    session_id: String,
    cwd: PathBuf,
    expires_unix: u64,
    owner: Option<String>,
    item: String,
}

pub(super) struct Binding {
    pub(super) owner: Option<String>,
    pub(super) item: String,
}

/// Read a workspace-bound session record from the host's trusted launcher configuration.
#[cfg(unix)]
pub(super) fn binding(session: &str, workspace: &Path) -> Option<Binding> {
    let config = trusted_toml(Path::new("/etc/plangraph/push-guard-sessions.toml"))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    select(config, session, workspace, now)
}

/// Hosts without a trusted session configuration cannot establish a push identity.
#[cfg(not(unix))]
pub(super) fn binding(_session: &str, _workspace: &Path) -> Option<Binding> {
    None
}

/// Resolve exactly one unexpired session record for the canonical Git workspace.
#[cfg(unix)]
fn select(config: Sessions, session: &str, workspace: &Path, now: u64) -> Option<Binding> {
    if config.schema_version != 1 || session.is_empty() || !workspace.is_absolute() {
        return None;
    }
    let mut matches = config
        .sessions
        .into_iter()
        .filter(|row| row.session_id == session);
    let record = matches.next()?;
    if matches.next().is_some()
        || record.expires_unix <= now
        || !record.cwd.is_absolute()
        || fs::canonicalize(workspace).ok()? != fs::canonicalize(record.cwd).ok()?
    {
        return None;
    }
    Some(Binding {
        owner: record.owner,
        item: record.item,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A numbered seat name is usable only for its registered tool session and workspace.
    #[test]
    fn push_session_binding_requires_one_current_workspace_record() {
        let workspace = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let path = workspace.path().display();
        let row = format!(
            "[[sessions]]\nsession_id = 'engine-fixture'\ncwd = '{path}'\nexpires_unix = 400\nowner = 'writer-fixture'\nitem = 'plangraph:FIXTURE-LANE'\n"
        );
        let read = |rows: &str| toml::from_str(&format!("schema_version = 1\n{rows}")).unwrap();
        let binding = select(read(&row), "engine-fixture", workspace.path(), 399).unwrap();
        assert_eq!(binding.owner.as_deref(), Some("writer-fixture"));
        assert_eq!(binding.item, "plangraph:FIXTURE-LANE");
        assert!(select(read(&row), "stranger", workspace.path(), 399).is_none());
        assert!(select(read(&row), "engine-fixture", other.path(), 399).is_none());
        assert!(select(read(&row), "engine-fixture", workspace.path(), 400).is_none());
        assert!(select(
            read(&format!("{row}{row}")),
            "engine-fixture",
            workspace.path(),
            399
        )
        .is_none());
    }
}
