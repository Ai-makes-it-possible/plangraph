//! Turn failed jobs into bounded, platform-specific replay commands.

use super::{Platform, Red, Replayed};
use crate::ci_watch::{github::Github, logs, train_reds};
use crate::fast_checks::red::{cargo_target, RustFailures};
use pg_worker_core::host_command::capture;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, process::Command, sync::LazyLock, time::Duration};

#[path = "early_hint.rs"]
mod early_hint;

const BUDGET: Duration = Duration::from_secs(900);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Check {
    Pytest(String),
    Rust(String),
    Cargo(Vec<String>),
}

/// Strip forge timestamps and terminal colors before processing libtest records.
fn log_line(line: &str) -> &str {
    let line = line
        .splitn(3, '\t')
        .nth(2)
        .filter(|text| text.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(line);
    line.split_once(' ')
        .filter(|(stamp, _)| stamp.as_bytes().get(10) == Some(&b'T') && stamp.ends_with('Z'))
        .map_or(line, |(_, text)| text)
}

/// Get the failed steps when the general job log exceeded the CI Watch size limit.
fn failed_log(gh: &mut impl Github, red: &Red, job: u64) -> String {
    let log = gh.log(job).unwrap_or_default();
    if !log.is_empty() && !log.contains("[log truncated") {
        return log;
    }
    gh.failed_log(red.run, red.attempt, job).unwrap_or_default()
}

/// Drop terminal colors and forge prefixes from every line of a job log.
fn normalized(log: &str) -> String {
    static ANSI: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
    let plain = ANSI.replace_all(log, "");
    plain.lines().map(log_line).collect::<Vec<_>>().join("\n")
}

/// The selectors of one job: what the general reader names, and only when it names nothing the
/// one early-hint shape.
fn select(log: &str, step: &str) -> BTreeSet<Check> {
    let selected = named(log);
    if selected.is_empty() {
        early_hint::bind(log, step)
    } else {
        selected
    }
}

/// Spell a Cargo target as the binary of a selector.
fn selector_binary(target: &str) -> String {
    target
        .strip_suffix("/lib")
        .map(str::to_owned)
        .unwrap_or_else(|| target.replace("/test/", "::").replace("/bin/", "::bin/"))
}

/// Collect exact nextest, libtest and pytest selectors from one job.
fn named(log: &str) -> BTreeSet<Check> {
    let mut checks = BTreeSet::new();
    let normalized = normalized(log);
    for name in logs::named_failures(&normalized) {
        if train_reds::valid_node(&name) {
            checks.insert(Check::Pytest(name));
        } else if train_reds::rust_case(&name).is_some() {
            checks.insert(Check::Rust(name));
        }
    }
    let mut failures = RustFailures::default();
    let mut cases = Vec::new();
    let mut failed_targets = BTreeSet::new();
    for line in normalized.lines() {
        failures.observe(line);
        if let Some(binary) = cargo_target(line).filter(|_| line.trim_start().starts_with('`')) {
            failed_targets.insert(binary);
        }
        if let Some(binary) =
            cargo_target(line).filter(|_| line.trim_start().starts_with("error: test failed"))
        {
            if let Some(group) = failures.groups.pop() {
                cases.push((binary, group));
            }
        }
    }
    for (binary, group) in cases {
        if !failed_targets.is_empty() && !failed_targets.contains(&binary) {
            continue;
        }
        let binary = selector_binary(&binary);
        for name in group {
            let selector = format!("{binary} {name}");
            if train_reds::rust_case(&selector).is_some() {
                checks.insert(Check::Rust(selector));
            }
        }
    }
    checks
}

/// Read simple Cargo steps with identical names in the candidate Windows workflow.
fn windows_job(source: &str, job: &str, row: &Value) -> Result<BTreeSet<Check>, String> {
    use saphyr::{LoadableYamlNode, Yaml};
    let docs = Yaml::load_from_str(source).map_err(|error| error.to_string())?;
    let steps = docs
        .first()
        .and_then(|doc| doc.as_mapping_get("jobs"))
        .and_then(|jobs| jobs.as_mapping_get(job))
        .and_then(|job| job.as_mapping_get("steps"))
        .and_then(Yaml::as_sequence)
        .ok_or("Windows workflow job has no steps")?;
    failed_steps(row)
        .into_iter()
        .map(|failed| {
            let mut same = steps.iter().filter(|step| {
                step.as_mapping_get("name").and_then(Yaml::as_str) == failed["name"].as_str()
            });
            let (Some(step), None) = (same.next(), same.next()) else {
                return Err("failed Windows step is absent or its name is ambiguous".into());
            };
            let run = step
                .as_mapping_get("run")
                .and_then(Yaml::as_str)
                .ok_or("failed Windows step has no command")?;
            let args: Vec<_> = run.split_ascii_whitespace().map(str::to_owned).collect();
            if run.lines().count() != 1 || !valid_cargo(&args) {
                return Err("failed Windows step requires a native replay recipe".into());
            }
            Ok(Check::Cargo(args))
        })
        .collect()
}

/// Accept direct Cargo argv without tests: a test is proven by its own pass line, not by an exit
/// status. Shell syntax and workflow expressions require a separate recipe.
fn valid_cargo(args: &[String]) -> bool {
    matches!(args, [cargo, verb, ..] if cargo == "cargo" && ["check", "build", "clippy", "fmt"].contains(&verb.as_str()))
        && args.iter().all(|word| {
            word.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_./:=,".contains(&byte))
        })
}

/// Replay every open red on this host and, for Windows jobs, on a native Windows host.
pub(super) fn run(
    gh: &mut impl Github,
    head: &str,
    open: &[(Red, Vec<Value>)],
    checkout: &Path,
    python: &dyn Fn() -> Command,
) -> Result<Vec<Replayed>, String> {
    run_with(gh, open, checkout, &mut |platform, checks| match platform {
        Platform::Linux if !cfg!(target_os = "linux") => {
            Err("prior CI: Linux checks require a Linux work host".into())
        }
        Platform::Linux => execute(checkout, checks, python),
        Platform::Windows => route_windows(checkout, head, checks, python),
    })
}

/// Run known checks for each red job of every open attempt, each distinct check once. Every
/// platform's set must pass; an unsupported failure leaves the branch blocked.
pub(super) fn run_with(
    gh: &mut impl Github,
    open: &[(Red, Vec<Value>)],
    checkout: &Path,
    runner: &mut dyn FnMut(Platform, BTreeSet<Check>) -> Result<(), String>,
) -> Result<Vec<Replayed>, String> {
    let mut linux = BTreeSet::new();
    let mut windows = BTreeSet::new();
    for (red, job) in open
        .iter()
        .flat_map(|(red, jobs)| jobs.iter().map(move |job| (red, job)))
    {
        let name = job["name"].as_str().ok_or("missing failed job name")?;
        if name == "ci-gate" && red.jobs.len() > 1 && gate_failed_on_dependencies(job) {
            continue;
        }
        let id = job["id"].as_u64().ok_or("missing failed job ID")?;
        let windows_key = match name {
            "Rust spawner and worker core tests on Windows" => Some("rust-windows"),
            "Rust pg-worker-core tests on Windows" => Some("rust-windows-core"),
            _ => None,
        };
        let mut selected = BTreeSet::new();
        if one_failed_step(job) {
            let step = unique_failed_step(job);
            selected = select(&failed_log(gh, red, id), step);
            if selected.is_empty() {
                // a full log without step boundaries cannot attribute its lines
                let pinned = gh.failed_log(red.run, red.attempt, id).unwrap_or_default();
                selected = select(&pinned, step);
            }
            if let Some(key) = windows_key.filter(|_| selected.is_empty()) {
                let source = super::git::out(
                    checkout,
                    &[
                        "show",
                        &format!("{}:.github/workflows/tests.yml", red.failed_head),
                    ],
                )
                .map_err(|_| "prior CI: pinned Windows workflow object is unavailable")?;
                selected = windows_job(&source, key, job)
                    .map_err(|error| format!("prior CI: {name}: {error}"))?;
            }
        }
        if selected.is_empty() {
            return Err(format!(
                "prior CI: run {} job {id} ({}) has no exact replay: it needs exactly one failed step with a named failed test or a Windows Cargo build step; only a verified full green run on this branch clears it",
                red.run,
                logs::scrub(name)
            ));
        }
        if windows_key.is_some() {
            windows.extend(selected);
        } else {
            linux.extend(selected);
        }
    }
    let mut replayed = Vec::new();
    for (platform, checks) in [(Platform::Linux, linux), (Platform::Windows, windows)] {
        if checks.is_empty() {
            continue;
        }
        runner(platform, checks.clone())?;
        replayed.extend(checks.into_iter().map(|check| Replayed {
            platform,
            check,
            passed: true,
        }));
    }
    Ok(replayed)
}

/// The aggregate Gate step follows red dependencies. Independent gate failures require proof.
fn gate_failed_on_dependencies(job: &Value) -> bool {
    matches!(failed_steps(job).as_slice(), [step] if step["name"] == "Gate")
}

/// Names from one failed step prove nothing about a second, an interrupted or an unlisted one.
fn one_failed_step(job: &Value) -> bool {
    let unpassed: Vec<_> = job["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|step| {
            !matches!(
                step["conclusion"].as_str(),
                Some("success" | "skipped" | "neutral")
            )
        })
        .collect();
    matches!(unpassed.as_slice(), [step] if step["conclusion"] == "failure")
}

/// The name of the failed step, or nothing when another step of the job has the same name.
fn unique_failed_step(job: &Value) -> &str {
    let name = failed_steps(job)[0]["name"].as_str().unwrap_or_default();
    let same = job["steps"].as_array().map_or(0, |steps| {
        steps.iter().filter(|step| step["name"] == name).count()
    });
    if same == 1 {
        name
    } else {
        ""
    }
}

fn failed_steps(job: &Value) -> Vec<&Value> {
    job["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|step| step["conclusion"] == "failure")
        .collect()
}

/// Run the Windows inventory on a native Windows checkout of the pinned head.
fn route_windows(
    checkout: &Path,
    head: &str,
    checks: BTreeSet<Check>,
    python: &dyn Fn() -> Command,
) -> Result<(), String> {
    if cfg!(windows) {
        return execute(checkout, checks, python);
    }
    let host = std::env::var("PLANGRAPH_CI_WINDOWS_HOST").map_err(|_| {
        "prior CI: set PLANGRAPH_CI_WINDOWS_HOST to the native Windows registry host"
    })?;
    route_to(&host, checkout, head, &checks, capture)
}

/// One `host-run` call fetches and checks out the head, then runs the checks in sequence: each
/// gets its own budget and the routing one more.
fn route_to(
    host: &str,
    checkout: &Path,
    head: &str,
    checks: &BTreeSet<Check>,
    call: impl FnOnce(&mut Command, Duration) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(checks).map_err(|error| error.to_string())?;
    let encoded: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut cmd = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    cmd.args(["host-run", "--host", host])
        .arg(checkout)
        .arg(format!(
            "plangraph land-train replay-prior-ci-windows --head {head} --checks {encoded}"
        ));
    let deadline = BUDGET * u32::try_from(checks.len() + 1).unwrap_or(u32::MAX);
    super::super::join_check::check_output(
        call(&mut cmd, deadline).map_err(|error| error.to_string())?,
    )
}

/// Refuse a routed Windows replay if it landed on WSL or on a different checkout.
pub(in crate::land) fn windows_cli(
    head: &str,
    encoded: &str,
    python: &dyn Fn() -> Command,
) -> Result<Vec<String>, String> {
    let checkout = Path::new(".");
    if !cfg!(windows) || super::git::out(checkout, &["rev-parse", "HEAD"])? != head {
        return Err("prior CI: expected the pinned head on native Windows".into());
    }
    if encoded.len() > 100_000
        || !encoded.len().is_multiple_of(2)
        || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("prior CI: invalid Windows replay inventory".into());
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let checks: BTreeSet<Check> =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if checks.is_empty() {
        return Err("prior CI: empty Windows replay inventory".into());
    }
    execute(checkout, checks, python)?;
    Ok(vec![format!("native Windows prior CI passed on {head}")])
}

/// A named test counts only by its own pass line: a skipped, ignored or missing test prints none.
fn reported(check: &Check, stdout: &str, stderr: &str) -> bool {
    match check {
        Check::Pytest(node) => {
            let pass = format!("PASSED {node}");
            stdout
                .lines()
                .any(|line| line == pass || line.starts_with(&format!("{pass} ")))
        }
        Check::Rust(selector) => stderr
            .lines()
            .any(|line| line.contains("PASS") && line.trim_end().ends_with(selector.as_str())),
        Check::Cargo(_) => true,
    }
}

/// Run the exact selector and require a reported pass rather than a skip or zero matches.
fn execute(
    checkout: &Path,
    checks: BTreeSet<Check>,
    python: &dyn Fn() -> Command,
) -> Result<(), String> {
    for check in checks {
        let mut command = match &check {
            Check::Pytest(node) if train_reds::valid_node(node) => {
                let mut cmd = python();
                cmd.args(["-B", "-m", "pytest", "-q", "--color=no", "-rp", "--", node]);
                cmd
            }
            Check::Rust(selector) if train_reds::rust_case(selector).is_some() => {
                let (binary, test) = selector.split_once(' ').unwrap();
                let package = binary.split("::").next().unwrap_or(binary);
                let manifest = crate::fast_check_packages::packages(checkout, &[], true, false)?
                    .into_iter()
                    .find(|entry| entry.name == package)
                    .ok_or_else(|| format!("prior CI: no Cargo manifest for {package}"))?
                    .manifest;
                let mut cmd = Command::new("cargo");
                cmd.args([
                    "nextest",
                    "run",
                    "--manifest-path",
                    &manifest,
                    "--no-tests=fail",
                    "--status-level=pass",
                    "--retries=0",
                    "-E",
                    &format!("binary_id(={binary}) & test(={test})"),
                ]);
                cmd
            }
            Check::Cargo(args) if valid_cargo(args) => {
                let mut cmd = Command::new(&args[0]);
                cmd.args(&args[1..]);
                cmd
            }
            _ => return Err("prior CI: invalid replay selector".into()),
        };
        let cwd = if matches!(check, Check::Cargo(_)) {
            checkout.join("rust")
        } else {
            checkout.to_path_buf()
        };
        crate::fast_checks::replay::scrub_test_env(&mut command);
        command.current_dir(cwd);
        pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::BUILD);
        let output = capture(&mut command, BUDGET).map_err(|error| error.to_string())?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reported = reported(&check, &stdout, &stderr);
        super::super::join_check::check_output(output)?;
        if !reported {
            return Err(format!("prior CI: {check:?} did not report a passing test"));
        }
        println!("prior CI replay passed: {check:?}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "replay_tests.rs"]
pub(super) mod tests;
