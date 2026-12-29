//! Release-time checks and restart for the separately provisioned owner web service.
use super::{
    has_shipped_unit_file, installed, main_pid, process, restart_plan, running, settle, shipped,
    systemctl, unit_dir, Limit, Manifest, Settled,
};
use crate::deploy_manifest::systemd::enabled;
use std::{io, path::Path};

pub(in crate::host_sync::release) const OWNER_WEB: &str = "pg-owner-web.service";

/// Report every running installed user service that still executes a replaced file.
pub(in crate::host_sync::release) fn check(repo: &Path, home: &Path) -> io::Result<()> {
    let manifest = Manifest::load_from_repo(repo).map_err(io::Error::other)?;
    let dir = unit_dir(home);
    if !has_shipped_unit_file(&manifest, &dir, true).map_err(io::Error::other)? {
        return Ok(());
    }
    let mut findings = Vec::new();
    for unit in running().map_err(io::Error::other)? {
        if !shipped(&manifest, &unit, true) || !installed(&dir, &unit) {
            continue;
        }
        let observed = main_pid(&unit).and_then(|pid| {
            if pid == 0 {
                Ok(None)
            } else {
                process::replaced(pid, home, &manifest)
            }
        });
        match observed {
            Ok(Some((_, reason))) | Err(reason) => findings.push(format!("{unit}: {reason}")),
            Ok(None) => {}
        }
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(findings.join("; ")))
    }
}

/// Restart the installed owner web only if it was enabled and running before the restart.
pub(in crate::host_sync::release) fn restart(
    repo: &Path,
    home: &Path,
    before_restart: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let run = || -> io::Result<()> {
        if !installed(&unit_dir(home), OWNER_WEB) {
            return Ok(());
        }
        if !running().map_err(io::Error::other)?.contains(OWNER_WEB) || !owner_enabled()? {
            return Ok(());
        }
        let manifest = Manifest::load_from_repo(repo).map_err(io::Error::other)?;
        before_restart()?;
        restart_plan::restart_unit(OWNER_WEB, "try-restart").map_err(io::Error::other)?;
        systemctl(&["is-active", OWNER_WEB]).map_err(io::Error::other)?;
        match settle(
            OWNER_WEB,
            Some("plangraph"),
            home,
            &manifest,
            false,
            &mut Limit::new(),
        ) {
            Settled::Live(_) => {
                println!("RESTARTED {OWNER_WEB}");
                Ok(())
            }
            Settled::Unready(why) | Settled::Absent(why) => Err(io::Error::other(why)),
        }
    };
    run().map_err(|error| io::Error::other(format!("{OWNER_WEB}: {error}")))
}

/// Read an installed unit's enabled state, including valid nonzero disabled replies.
fn owner_enabled() -> io::Result<bool> {
    use super::{output, Command, QUERY_LIMIT};
    let mut command = Command::new("systemctl");
    command.args(["--user", "is-enabled", OWNER_WEB]);
    let reply = output(&mut command, QUERY_LIMIT).map_err(io::Error::other)?;
    let state = String::from_utf8_lossy(&reply.stdout);
    Ok(match state.trim() {
        "" => return Err(io::Error::other("cannot read unit enablement")),
        state => enabled(state),
    })
}

/// Restore the pre-activation running service once its previous binary is back.
pub(in crate::host_sync::release) fn restore(home: &Path) -> Result<(), String> {
    if super::binary_dir(home).join("plangraph").is_file()
        && owner_enabled().map_err(|error| format!("{OWNER_WEB}: {error}"))?
    {
        restart_plan::restart_unit(OWNER_WEB, "restart")
            .map_err(|error| format!("{OWNER_WEB}: {error}"))?;
    }
    Ok(())
}
