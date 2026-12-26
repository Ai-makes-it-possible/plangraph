//! The restart pass on a real computer.

use super::{memory::tell_once, pass, start::Shell, Revive, BOOT_QUIET_S};
use crate::session::{
    paths::var,
    process,
    restart::{
        cli::{required_roles, Machine},
        lifecycle::{Ctx, Host},
    },
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// The longest one tmux or systemd command may take.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Commands run with this process's environment as it is: what tmux starts inherits it.
struct System;

impl Shell for System {
    fn run(&self, argv: &[String]) -> io::Result<(i32, String, String)> {
        let (program, rest) = argv
            .split_first()
            .ok_or_else(|| io::Error::other("empty command"))?;
        let out = process::capture(Command::new(program).args(rest), None, TIMEOUT)?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}

/// The boot quiet in seconds: the default, or the setting when it is a finite number that is
/// not negative.
fn boot_quiet(setting: Option<&str>) -> Option<f64> {
    setting.map_or(Some(BOOT_QUIET_S), |text| {
        text.trim()
            .parse::<f64>()
            .ok()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
    })
}

/// Run one pass on this computer and print its decisions.
pub(in crate::session::restart) fn main(
    machine: &Machine,
    ctx: &Ctx,
    args: &[String],
    ops: &Path,
) -> i32 {
    let apply = match args {
        [] => false,
        [flag] if flag == "--apply" => true,
        _ => {
            eprintln!("usage: session-lifecycle revive [--apply]");
            return 2;
        }
    };
    let home = std::env::home_dir().unwrap_or_default();
    let memory = var("REVIVE_STATE")
        .map_or_else(|| home.join(".local/state/plangraph-revive"), PathBuf::from);
    let told = memory.join("roles.told");
    let roles = match required_roles(ops) {
        Ok(roles) => roles,
        Err(error) => {
            // Told once: the pass runs every minute.
            if apply && tell_once(&told, machine.now()) {
                machine.alert(&format!("revive: {error}"));
            } else {
                eprintln!("revive: {error}");
            }
            return 1;
        }
    };
    if apply {
        let _ = fs::remove_file(&told);
    }
    let Some(boot_quiet_s) = boot_quiet(var("PG_REVIVE_BOOT_QUIET_S").as_deref()) else {
        eprintln!("revive: PG_REVIVE_BOOT_QUIET_S is no number of seconds");
        return 2;
    };
    let revive = Revive {
        host: machine,
        shell: &System,
        config: machine.config.clone(),
        proc_root: var("PLANGRAPH_PROC_ROOT").map_or_else(|| "/proc".into(), PathBuf::from),
        memory,
        state: ctx.state.clone(),
        program: home.join(".local/bin/claude"),
        local: ctx.host.clone(),
        roles,
        boot_quiet_s,
    };
    let report = pass(&revive, apply);
    for line in &report.lines {
        println!("{line}");
    }
    report.code
}

#[cfg(test)]
mod tests {
    use super::{boot_quiet, BOOT_QUIET_S};

    #[test]
    fn the_boot_quiet_is_a_finite_number_of_seconds_that_is_not_negative() {
        assert_eq!(boot_quiet(None), Some(BOOT_QUIET_S));
        assert_eq!(boot_quiet(Some("0")), Some(0.0));
        assert_eq!(boot_quiet(Some("120.5")), Some(120.5));
        for bad in ["-1", "inf", "NaN", "900s", ""] {
            assert_eq!(boot_quiet(Some(bad)), None, "{bad}");
        }
    }
}
