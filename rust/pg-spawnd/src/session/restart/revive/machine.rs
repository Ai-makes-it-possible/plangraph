//! The restart pass on a real computer.

use super::{pass, start::Shell, Revive, BOOT_QUIET_S};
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
            if apply && !told.exists() {
                machine.alert(&format!("revive: {error}"));
                let _ = fs::create_dir_all(&memory).and_then(|()| fs::write(&told, ""));
            } else {
                eprintln!("revive: {error}");
            }
            return 1;
        }
    };
    if apply {
        let _ = fs::remove_file(&told);
    }
    let quiet = var("PG_REVIVE_BOOT_QUIET_S").map(|s| s.parse::<f64>());
    let Ok(boot_quiet_s) = quiet.transpose() else {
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
        boot_quiet_s: boot_quiet_s.unwrap_or(BOOT_QUIET_S),
    };
    let report = pass(&revive, apply);
    for line in &report.lines {
        println!("{line}");
    }
    report.code
}
