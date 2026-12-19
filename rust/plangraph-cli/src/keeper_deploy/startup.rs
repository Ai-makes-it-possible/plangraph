//! Prove native merge refresh started in the Keeper invocation the deploy started.
use super::{checked, KEEPER};
use crate::keeper_policy::NATIVE_REFRESH_READY;
use std::{
    process::Command,
    time::{Duration, Instant},
};

/// Read the current invocation from the systemd user manager.
pub(super) fn invocation(limit: Duration) -> Result<String, String> {
    checked(
        Command::new("systemctl").args(["--user", "show", "-p", "InvocationID", "--value", KEEPER]),
        limit,
        "read Keeper invocation",
    )
    .map(|value| value.trim().to_owned())
}

/// Confirm the restart's own startup record and that the same invocation is still current.
pub(super) fn verify(started: &str, deadline: Instant) -> Result<(), String> {
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let missing = format!("keeper_native_refresh_missing invocation={started}");
    let record = checked(
        Command::new("journalctl").args([
            "--user",
            "--quiet",
            "--no-pager",
            &format!("--user-unit={KEEPER}"),
            "--output=cat",
            "--lines=1",
            &format!("_SYSTEMD_INVOCATION_ID={started}"),
            &format!("MESSAGE={NATIVE_REFRESH_READY}"),
        ]),
        remaining(),
        &missing,
    )?;
    if !record.lines().any(|line| line == NATIVE_REFRESH_READY) {
        return Err(missing);
    }
    if invocation(remaining())? != started {
        return Err(format!("keeper_invocation_changed invocation={started}"));
    }
    Ok(())
}
