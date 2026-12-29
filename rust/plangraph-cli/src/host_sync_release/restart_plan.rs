//! Plan from a verified installation and an owner-supplied process snapshot, and apply the
//! plan: an idle process older than the install is restarted through the systemd user unit
//! that owns it; a busy one is drained (listed with its runs, never signalled) and restarted by
//! a later run once its runs have ended.
use super::{readback, Env};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::File,
    io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Process {
    pid: u32,
    checkout: PathBuf,
    started_at_ms: u64,
    active_runs: Option<Vec<String>>,
    /// The systemd user unit that owns the process; without one a restart is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unit: Option<String>,
}

#[derive(Serialize)]
struct PlanRow {
    #[serde(flatten)]
    process: Process,
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<String>,
}

/// Restarts one systemd user unit.
trait Restarter {
    fn restart(&mut self, unit: &str) -> Result<(), String>;
}

struct SystemctlUser;

impl Restarter for SystemctlUser {
    /// Apply a restart selected from the unit's process inventory.
    fn restart(&mut self, unit: &str) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if unit == super::live_services::release::OWNER_WEB {
            let home = Env::from_process().home.ok_or("HOME is not set")?;
            return super::live_services::release::restart_requested(&home)
                .map_err(|error| error.to_string());
        }
        let output = std::process::Command::new("systemctl")
            .args(["--user", "restart", "--", unit])
            .output()
            .map_err(|error| format!("systemctl: {error}"))?;
        restart_result(output)
    }
}

/// Bound the owner-web stop/start without truncating other units' systemd stop budgets.
#[cfg(target_os = "linux")]
pub(super) fn restart_owner_unit(action: &str) -> Result<(), String> {
    let mut command = std::process::Command::new("systemctl");
    command.args([
        "--user",
        action,
        "--",
        super::live_services::release::OWNER_WEB,
    ]);
    let output =
        pg_worker_core::host_command::capture(&mut command, std::time::Duration::from_secs(120))
            .map_err(|error| format!("systemctl: {error}"))?;
    restart_result(output)
}

fn restart_result(output: std::process::Output) -> Result<(), String> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "systemctl {}: {}",
        output.status,
        stderr.lines().last().unwrap_or("").trim()
    ))
}

/// Accept an exact systemd unit argument, including systemd's hex escapes.
pub(super) fn valid_unit(unit: &str) -> bool {
    !unit.is_empty()
        && !unit.starts_with('-')
        && unit.len() <= 255
        && unit.split('\\').enumerate().all(|(index, token)| {
            let tail = if index == 0 {
                token
            } else if token.as_bytes().get(..3).is_some_and(|escape| {
                escape[0] == b'x' && escape[1..].iter().all(u8::is_ascii_hexdigit)
            }) {
                &token[3..]
            } else {
                return false;
            };
            tail.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_@.-:".contains(&byte))
        })
}

#[cfg(test)]
#[test]
/// A hex escape is accepted as one unit token and malformed escapes are rejected.
fn restart_plan_validates_systemd_unit_escapes() {
    assert!(valid_unit(r"a\x2db.service"));
    for invalid in [r"a\", r"a\x2.service", r"a\xzg.service", r"a\*b.service"] {
        assert!(!valid_unit(invalid), "{invalid}");
    }
}

pub(super) fn modified_ms(stamp: &File) -> io::Result<u64> {
    let modified = stamp
        .metadata()?
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    u64::try_from(modified.as_millis()).map_err(io::Error::other)
}

/// An idle process restarts, a busy one drains and unread work holds.
fn work_action(active_runs: &Option<Vec<String>>) -> &'static str {
    match active_runs {
        None => "hold_unknown_work",
        Some(runs) if runs.is_empty() => "restart",
        Some(_) => "drain",
    }
}

fn plan(
    repo: &Path,
    head: &str,
    inventory: &Path,
    home: &Path,
    keeper: bool,
) -> io::Result<(u64, Vec<PlanRow>)> {
    let repo = repo.canonicalize()?;
    let receipt = readback(&repo, head, home, keeper, super::Readback::Full)?;
    let installed_at_ms = receipt["installed_at_ms"]
        .as_u64()
        .ok_or_else(|| io::Error::other("release readback has no install marker time"))?;
    let processes: Vec<Process> = serde_json::from_reader(File::open(inventory)?)?;
    let mut pids = BTreeSet::new();
    let mut rows = Vec::with_capacity(processes.len());
    for process in processes {
        if process.pid == 0
            || !pids.insert(process.pid)
            || process.started_at_ms == 0
            || process
                .unit
                .as_deref()
                .is_some_and(|unit| !valid_unit(unit))
        {
            return Err(io::Error::other(format!(
                "invalid process identity in release inventory: {}",
                process.pid
            )));
        }
        let action = match process.checkout.canonicalize() {
            Err(_) => "hold_unknown_checkout",
            Ok(_) if !process.checkout.is_absolute() => "hold_unknown_checkout",
            Ok(checkout) if checkout != repo => "refuse_checkout",
            Ok(_) if process.started_at_ms > installed_at_ms => "keep",
            Ok(_) if process.started_at_ms == installed_at_ms => "hold_ambiguous_start",
            Ok(_) => work_action(&process.active_runs),
        };
        rows.push(PlanRow {
            process,
            action,
            result: None,
        });
    }
    Ok((installed_at_ms, rows))
}

/// Restart each unit whose every process is planned for restart, once. A unit that also owns
/// a drained or held process is not restarted, because the restart would stop that process.
/// Returns whether every attempted restart succeeded.
fn apply(rows: &mut [PlanRow], restarter: &mut dyn Restarter) -> bool {
    let mut units: BTreeMap<&str, bool> = BTreeMap::new();
    for row in rows.iter() {
        if let Some(unit) = row.process.unit.as_deref() {
            *units.entry(unit).or_insert(true) &= row.action == "restart";
        }
    }
    let outcomes: BTreeMap<String, Result<(), String>> = units
        .into_iter()
        .filter(|(_, restartable)| *restartable)
        .map(|(unit, _)| (unit.to_owned(), restarter.restart(unit)))
        .collect();
    let mut clean = true;
    for row in rows.iter_mut() {
        row.result = Some(match (row.action, row.process.unit.as_deref()) {
            ("restart", None) => "hold_no_restart_path".into(),
            ("restart", Some(unit)) => match outcomes.get(unit) {
                Some(Ok(())) => "restarted".into(),
                Some(Err(error)) => {
                    clean = false;
                    format!("restart_failed: {error}")
                }
                None => "hold_unit_busy".into(),
            },
            ("drain", _) => "drained".into(),
            (action, _) => action.into(),
        });
    }
    clean
}

/// Put services that execute a replaced file (unit, main process, work in flight) through the
/// same apply step: an idle one restarts, a busy or unreadable one stays. Returns each result.
#[cfg(target_os = "linux")]
pub(super) fn apply_replaced(
    checkout: &Path,
    services: Vec<(String, u32, Option<Vec<String>>)>,
) -> BTreeMap<String, String> {
    let mut rows: Vec<_> = services
        .into_iter()
        .map(|(unit, pid, active_runs)| PlanRow {
            action: work_action(&active_runs),
            process: Process {
                pid,
                checkout: checkout.into(),
                started_at_ms: 0,
                active_runs,
                unit: Some(unit),
            },
            result: None,
        })
        .collect();
    apply(&mut rows, &mut SystemctlUser);
    rows.into_iter()
        .filter_map(|row| Some((row.process.unit?, row.result?)))
        .collect()
}

fn command(args: &[OsString], verb: &str, restarter: Option<&mut dyn Restarter>) -> i32 {
    let (repo, head, inventory, keeper) = match args {
        [repo, head, inventory] => (repo, head, inventory, false),
        [repo, head, inventory, flag] if flag == "--with-keeper-backup" => {
            (repo, head, inventory, true)
        }
        _ => {
            eprintln!("usage: host-sync {verb} REPO HEAD INVENTORY [--with-keeper-backup]");
            return 2;
        }
    };
    let result = Env::from_process()
        .home
        .zip(head.to_str())
        .ok_or_else(|| io::Error::other("HOME and a full checkout commit ID are required"))
        .and_then(|(home, head)| {
            let keeper =
                super::keeper_backup(&home, keeper.then_some(true)).map_err(io::Error::other)?;
            plan(Path::new(repo), head, Path::new(inventory), &home, keeper)
        });
    let (installed_at_ms, mut rows) = match result {
        Ok(planned) => planned,
        Err(error) => {
            eprintln!("FAIL release restart plan: {error}");
            return 1;
        }
    };
    let clean = restarter.is_none_or(|restarter| apply(&mut rows, restarter));
    println!(
        "{}",
        json!({
            "head": head.to_string_lossy(),
            "installed_at_ms": installed_at_ms,
            "processes": rows,
        })
    );
    i32::from(!clean)
}

/// `--plan-release-restart`: print the plan; changes nothing.
pub(in crate::host_sync) fn run(args: &[OsString]) -> i32 {
    command(args, "--plan-release-restart", None)
}

/// `--apply-release-restart`: restart the units of idle processes older than the install,
/// list drained ones with their runs, and print the plan with each row's result; exits 1 when
/// a restart failed.
pub(in crate::host_sync) fn apply_run(args: &[OsString]) -> i32 {
    command(args, "--apply-release-restart", Some(&mut SystemctlUser))
}
