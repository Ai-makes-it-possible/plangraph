//! Private, per-handover inputs for the digest run by the actual successor session.

use super::super::prompt;
use crate::session::paths::shell_quote;
use std::path::{Path, PathBuf};

const BINDING: &str = "digest.json";
const STOPPED: &str = "digest.stopped";

fn sidecar(card: &Path, name: &str) -> PathBuf {
    card.with_file_name(name)
}

pub(in crate::session::restart) fn stage(
    role: &str,
    predecessor: &str,
    card: &Path,
) -> std::io::Result<()> {
    let (binding, input) = binding(role, predecessor, card)?;
    prompt::publish(&binding, &input)
}

fn binding(role: &str, predecessor: &str, card: &Path) -> std::io::Result<(PathBuf, String)> {
    if !crate::session::request::valid_id(predecessor) {
        return Err(std::io::Error::other("invalid ready digest predecessor"));
    }
    let card = std::path::absolute(card)?;
    let input = serde_json::json!([role, predecessor, card]).to_string();
    Ok((sidecar(&card, BINDING), input))
}

pub(in crate::session::restart) fn record_stop(
    card: &Path,
    predecessor: &str,
) -> std::io::Result<()> {
    prompt::publish(&sidecar(card, STOPPED), predecessor)
}

pub(in crate::session::restart) fn directive(
    role: &str,
    predecessor: &str,
    handoff: &Path,
    card: &Path,
) -> Result<String, String> {
    let (binding, input) = binding(role, predecessor, card)
        .map_err(|error| format!("ready digest binding path unavailable: {error}"))?;
    let path = binding
        .to_str()
        .filter(|path| !path.contains(['`', '\n', '\r']) && !input.contains('`'))
        .ok_or("ready digest binding path cannot be quoted")?;
    Ok(format!(
        "Restart from handoff {}. Run `PLANGRAPH_READY_DIGEST_FILE={} PLANGRAPH_READY_DIGEST={} plangraph resume-digest --role {}` first. \
         A preview is incomplete. Give a brief startup response, then run the same command again \
         until it confirms the predecessor has stopped, before acting on carried orders.\n",
        handoff.display(), shell_quote(path), shell_quote(&input), shell_quote(role)
    ))
}
