//! Read-only rollout health probes.
use pg_worker_core::{host_command, redact, writer_families::python_command};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    io::{Seek, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

/// Retry one failed probe after a short pause, returning only the second failure.
pub(super) fn retry<T>(
    step: &str,
    mut probe: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    probe().or_else(|error| {
        eprintln!("RETRY host-sync {step}: {}", redact::redact(&error));
        std::thread::sleep(Duration::from_secs(1));
        probe()
    })
}

/// The Keeper needs about 40 seconds from its start until it answers.
pub(super) const KEEPER_START: Duration = Duration::from_secs(45);

/// Ask again until the probe answers within `limit` of the first try. Each try gets the time
/// that is left, so that a slow one cannot pass the limit.
pub(super) fn wait_for<T>(
    step: &str,
    limit: Duration,
    mut clock: impl FnMut() -> Duration,
    mut pause: impl FnMut(Duration),
    mut probe: impl FnMut(Duration) -> Result<T, String>,
) -> Result<T, String> {
    let start = clock();
    let mut told = false;
    let mut left = limit;
    loop {
        let error = match probe(left.min(PROBE_BUDGET)) {
            Ok(answer) if clock().saturating_sub(start) <= limit => return Ok(answer),
            Ok(_) => format!("no answer within {} s", limit.as_secs()),
            Err(error) => error,
        };
        if !told {
            eprintln!("RETRY host-sync {step}: {}", redact::redact(&error));
            told = true;
        }
        pause(Duration::from_secs(2).min(limit.saturating_sub(clock().saturating_sub(start))));
        left = limit.saturating_sub(clock().saturating_sub(start));
        if left.is_zero() {
            return Err(error);
        }
    }
}

/// Run one bounded command on the candidate checkout and surface its sanitized failure.
pub(super) fn command(repo: &Path, program: &OsStr, args: &[&str]) -> Result<String, String> {
    capture(repo, Command::new(program).args(args))
}

/// The longest one health command may take.
const PROBE_BUDGET: Duration = Duration::from_secs(30);

/// Run a fully configured health command within the rollout probe budget.
fn capture(repo: &Path, command: &mut Command) -> Result<String, String> {
    capture_within(repo, command, PROBE_BUDGET)
}

/// Run a fully configured health command within `budget`.
fn capture_within(repo: &Path, command: &mut Command, budget: Duration) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = host_command::capture(command.current_dir(repo).stdin(Stdio::null()), budget)
        .map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Exercise each installed executable at its harmless CLI entry point.
pub(super) fn binary_health(repo: &Path, bin: &Path, names: &[String]) -> Result<(), String> {
    let isolated = retry("binary-health setup", || {
        tempfile::tempdir().map_err(|e| e.to_string())
    })?;
    for name in names {
        retry("binary-health", || {
            binary_probe(repo, &bin.join(name), isolated.path(), name)
        })?;
    }
    Ok(())
}

/// Invoke one installed binary using its read-only entry point.
fn binary_probe(repo: &Path, exe: &Path, isolated: &Path, name: &str) -> Result<(), String> {
    let probe = name.strip_suffix(".exe").unwrap_or(name);
    let (args, usage_exit) = match probe {
        "plangraph" => return seats_probe(repo, exe, isolated),
        "pg-spawnd" => {
            command(repo, exe.as_os_str(), &["health", "probe", "--json"])?;
            return Ok(());
        }
        "pg-disk-hygiene" | "pg-worktree-sweep" | "flow-watchdog" | "pg-process-cwds" => {
            (&["--help"][..], 1)
        }
        "pg-keeper-backup" => (&["--help"][..], 2),
        "pg-ctx" | "turn-budget-hook" => (&["--help"][..], 0),
        "og-memory" => (&["snapshot-pull", "--dry-run"][..], 0),
        _ => (&["--version"][..], 0),
    };
    let output = host_command::capture(
        Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .current_dir(isolated)
            .env_clear()
            .env("HOME", isolated)
            .env("USERPROFILE", isolated),
        Duration::from_secs(30),
    )
    .map_err(|e| format!("{name}: {e}"))?;
    if !output.status.success() && output.status.code() != Some(usage_exit) {
        return Err(format!(
            "{name} exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// The controller CLI answers a real read-only request, so a program without the gate command
/// fails. The request needs the candidate's family table, so the interpreter setting stays.
fn seats_probe(repo: &Path, exe: &Path, isolated: &Path) -> Result<(), String> {
    let failed = |why: String| format!("plangraph routing-policy required-seats: {why}");
    let mut request = tempfile::tempfile().map_err(|e| failed(e.to_string()))?;
    writeln!(
        request,
        r#"{{"families":["xiaomi","gpt"],"writers":["google"]}}"#
    )
    .and_then(|()| request.rewind())
    .map_err(|e| failed(e.to_string()))?;
    let mut command = Command::new(exe);
    command
        .args(["routing-policy", "required-seats"])
        .stdin(Stdio::from(request))
        .current_dir(isolated)
        .env("PYTHONDONTWRITEBYTECODE", "1");
    for (key, value) in python_command(Some(repo)).get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    let output = host_command::capture_with_stdin(&mut command, Instant::now() + PROBE_BUDGET)
        .map_err(|e| failed(e.to_string()))?;
    if !output.status.success() {
        return Err(failed(format!(
            "exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    match serde_json::from_slice::<Vec<usize>>(&output.stdout) {
        Ok(seats) if seats == [0, 1] => Ok(()),
        _ => Err(failed("the answer is not [0,1]".into())),
    }
}

/// Dispatch a configured read-only health probe without a shell.
pub(super) fn health(repo: &Path, argv: &[String]) -> Result<(), String> {
    health_within(repo, argv, PROBE_BUDGET)
}

/// The same probe within `budget`.
pub(super) fn health_within(repo: &Path, argv: &[String], budget: Duration) -> Result<(), String> {
    let args = argv[1..].iter().map(String::as_str).collect::<Vec<_>>();
    capture_within(repo, Command::new(&argv[0]).args(args), budget).map(|_| ())
}

/// Plan a research seat with the configured spawner's own routing and harness admission.
/// The route stops before launch preparation needs a Cargo target.
pub(super) fn research_route(argv: &[String]) -> Option<Vec<String>> {
    let verb = argv.iter().skip(1).position(|arg| arg == "spawn")? + 1;
    let mut route = argv[..verb].to_vec();
    route.extend(["route", "--role", "research", "--json", "--card"].map(str::to_owned));
    // The spawner requires a positive estimate. A route check sends no model request.
    route.push(
        serde_json::json!({"task": "Verify host rollout research routing", "estimate_tokens": 1})
            .to_string(),
    );
    Some(route)
}

/// Require an eligible local research route, or execute a site-supplied probe wrapper.
pub(super) fn spawn_health(repo: &Path, argv: &[String]) -> Result<(), String> {
    let Some(route) = research_route(argv) else {
        return health(repo, argv);
    };
    let output = capture(
        repo,
        Command::new(&route[0])
            .args(&route[1..])
            .env("PLANGRAPH_OWN_HARNESS", "on"),
    )?;
    let plan: serde_json::Value = serde_json::from_str(&output)
        .map_err(|error| format!("invalid research route: {error}"))?;
    if plan["first_leg"]["id"].as_str().is_none_or(str::is_empty)
        || plan["first_leg"]["harness"]
            .as_str()
            .is_none_or(str::is_empty)
    {
        return Err("no eligible research leg on this host".into());
    }
    Ok(())
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(in crate::host_sync::release) struct UnitBaseline {
    failed: BTreeSet<String>,
    running: BTreeSet<String>,
    cutoff: String,
    residual: BTreeSet<String>,
}

impl UnitBaseline {
    /// Capture running and failed units and the journal cutoff just before publication.
    pub(in crate::host_sync::release) fn capture(
        repo: &Path,
        carryover: &std::collections::BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let failed = failed_units(repo)?;
        let residual = carryover
            .iter()
            .filter(|(unit, invocation)| {
                if !failed.contains(*unit) {
                    return false;
                }
                match super::unit_retry::residual(repo, unit) {
                    Ok(current) => current.as_ref() == Some(*invocation),
                    Err(cause) => {
                        eprintln!(
                            "NOT VERIFIED {}: {cause}",
                            pg_worker_core::redact::redact(unit)
                        );
                        false
                    }
                }
            })
            .map(|(unit, _)| unit.clone())
            .collect();
        let mut running = list_units(repo, "--state=active")?;
        running.extend(list_units(repo, "--state=activating")?);
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|error| error.to_string())?;
        let cutoff = format!("--until=@{}.{:06}", time.as_secs(), time.subsec_micros());
        Ok(Self {
            failed,
            running,
            cutoff,
            residual,
        })
    }

    /// Confirm apparent new failures against results recorded before the install.
    pub(super) fn newly_failed(
        &self,
        repo: &Path,
        excluded: impl Fn(&str) -> bool,
    ) -> Result<Vec<String>, String> {
        let failed = failed_units(repo)?;
        let mut newly_failed = Vec::new();
        for unit in &failed {
            if excluded(unit) {
                continue;
            }
            if self.residual.contains(unit) {
                newly_failed.push(unit.clone());
                continue;
            }
            if self.failed.contains(unit) {
                continue;
            }
            let previous = last_result(repo, unit, &self.cutoff)?;
            if previous == Some(UnitResult::Failed) {
                continue;
            }
            if self.running.contains(unit) || previous == Some(UnitResult::Ran) {
                newly_failed.push(unit.clone());
            } else {
                eprintln!(
                    "INFO host-sync first-start failure: {}",
                    redact::redact(unit)
                );
            }
        }
        Ok(newly_failed)
    }
}

#[derive(PartialEq, Eq)]
enum UnitResult {
    Failed,
    Ran,
}

/// Read the latest completion from the user manager, even if the unit started again.
fn last_result(repo: &Path, unit: &str, cutoff: &str) -> Result<Option<UnitResult>, String> {
    const UNIT_FAILED: &str = "be02cf6855d2428ba40df7e9d022f03d";
    const UNIT_SUCCEEDED: &str = "7ad2d189f7e94e70a38c781354912448";
    const UNIT_STARTED: &str = "39f53479d3a045ac8e11786248231fbf";
    let result = command(
        repo,
        OsStr::new("journalctl"),
        &[
            "--user",
            "--quiet",
            "--no-pager",
            "--lines=1",
            "--output=json",
            "--output-fields=MESSAGE_ID",
            cutoff,
            "_COMM=systemd",
            &format!("USER_UNIT={unit}"),
            &format!("MESSAGE_ID={UNIT_FAILED}"),
            &format!("MESSAGE_ID={UNIT_SUCCEEDED}"),
            &format!("MESSAGE_ID={UNIT_STARTED}"),
        ],
    )?;
    if result.trim().is_empty() {
        return Ok(None);
    }
    let entry: serde_json::Value = serde_json::from_str(&result)
        .map_err(|error| format!("invalid completion record for {unit}: {error}"))?;
    match entry["MESSAGE_ID"].as_str() {
        Some(UNIT_FAILED) => Ok(Some(UnitResult::Failed)),
        Some(UNIT_SUCCEEDED | UNIT_STARTED) => Ok(Some(UnitResult::Ran)),
        _ => Err(format!("unknown completion record for {unit}")),
    }
}

/// Capture failed unit names without systemd's optional status glyph.
pub(super) fn failed_units(repo: &Path) -> Result<BTreeSet<String>, String> {
    list_units(repo, "--state=failed")
}

/// Read unit names for one manager activity state.
fn list_units(repo: &Path, state: &str) -> Result<BTreeSet<String>, String> {
    let result = command(
        repo,
        OsStr::new("systemctl"),
        &[
            "--user",
            "list-units",
            state,
            "--plain",
            "--full",
            "--no-legend",
            "--no-pager",
        ],
    )?;
    Ok(result
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let unit = match fields.next()? {
                "●" | "×" => fields.next()?,
                unit => unit,
            };
            Some(unit.to_owned())
        })
        .collect())
}

#[cfg(test)]
#[path = "rollout_health_wait_tests.rs"]
mod wait_tests;
