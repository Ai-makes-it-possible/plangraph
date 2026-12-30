//! Send the selected opening with the write and require the emitter to confirm it.
use super::Opening;
use crate::oversight::collect::{remote_command, Target, REMOTE_TIMEOUT};
use crate::oversight::config::valid_id;
use pg_worker_core::host_command::output;
use std::collections::BTreeMap;

pub(in crate::oversight) fn remote_ack(
    target: &Target,
    role: &str,
    id: &str,
    opening: Opening,
    flags: &BTreeMap<&str, &str>,
) -> Result<(), String> {
    if !valid_id(id) || !valid_id(role) {
        return Err("invalid inbox role or finding identifier".into());
    }
    let mut command = remote_command(target)?;
    let encoded = opening.to_string();
    command.args([
        "ack",
        id,
        "--role",
        role,
        "--host",
        &target.id,
        "--local-only",
        "--opening",
        &encoded,
    ]);
    for flag in ["--item", "--lesson", "--fix"] {
        if let Some(value) = flags.get(flag) {
            if value.is_empty()
                || !value
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"-_.:".contains(&ch))
            {
                return Err("invalid acknowledgement key or SHA".into());
            }
            command.args([flag, value]);
        }
    }
    let reply = output(&mut command, REMOTE_TIMEOUT)
        .map_err(|e| format!("remote acknowledgement failed: {e}"))?;
    let confirmed = opening.confirmation(id);
    if String::from_utf8_lossy(&reply)
        .lines()
        .any(|line| line == confirmed)
    {
        Ok(())
    } else {
        Err("remote emitter did not confirm the selected finding opening".into())
    }
}
