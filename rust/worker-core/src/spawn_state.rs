//! The spawner's state folder: one rule for every program that reads or names it.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The route and feeder ledger lives under XDG state, independently of the spawner run store.
pub fn routing_ledger(
    xdg: Option<&OsStr>,
    home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    xdg.map(Path::new)
        .map(Path::to_owned)
        .or_else(|| home().map(|dir| dir.join(".local/state")))
        .map(|base| base.join("plangraph/leg-state.sqlite"))
}

/// Resolve the state folder from the flag, `PLANGRAPH_SPAWN_STATE`, `XDG_STATE_HOME` or the
/// home folder, in that order. Empty values count as unset (unlike Python).
pub fn resolve_state(
    flag: Option<&str>,
    env_lookup: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, String> {
    let env = |key| env_lookup(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(flag) = flag.filter(|v| !v.is_empty()) {
        return Ok(flag.into());
    }
    if let Some(state) = env("PLANGRAPH_SPAWN_STATE") {
        return Ok(state);
    }
    if let Some(state) = env("XDG_STATE_HOME") {
        return Ok(state.join("plangraph"));
    }
    let home_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env(home_key)
        .map(|p| p.join(".local/state/plangraph"))
        .ok_or_else(|| "cannot resolve spawner state directory".into())
}
