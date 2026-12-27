//! Send the last batch placement hop with the detached caller's deadline and run identity.
use pg_worker_core::run::finalize::now;
use serde_json::{json, Value};
use std::{
    io::Write,
    process::Command,
    time::{Duration, Instant},
};

pub(super) use crate::adapter::BATCH_ADAPTER_UNTIL as UNTIL;
pub(super) const RUN_ID: &str = "PG_SPAWND_BATCH_RUN_ID";
pub(super) const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";
const UPTIME_PATH: &str = "/proc/uptime";
const TRANSPORT_MARGIN: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOCK_COMMAND: &str = r#"
binary=$(command -v pg-spawnd) || binary="$HOME/.local/bin/pg-spawnd"
exec "$binary" lane-admit --clock
"#;
// Check the loaded adapter, which the CLI then imports from the same module cache.
const CHECK_AND_LAUNCH: &str = r#"
python=$1
test "$2" = -m && test "$3" = plangraph.spawner.cli || exit 2
shift 3
exec "$python" -c '
import json, os, time
from plangraph.spawner import overflow

if any(isinstance(keys, tuple) and "forwarded_run_id" in keys
       for keys in overflow.native_spawn.__code__.co_consts):
    from plangraph.spawner import cli
    raise SystemExit(cli.main())

ended = time.time()
print(json.dumps(dict(run_id=os.environ["PG_SPAWND_BATCH_RUN_ID"], run_kind="native-codex",
    status="refused", exit_code=2, reason="remote_admission_source_incompatible",
    owner_freshness="current", receipt_complete=True, started=ended, ended=ended)))
raise SystemExit(2)
' "$@"
"#;

#[derive(Debug)]
enum PreparationError {
    Expired,
    ProbeFailed,
    UnreadableProbe,
    InvalidRequest,
}

impl PreparationError {
    /// A refusal before dispatch supplies no run identity for the origin to adopt.
    fn receipt(self) -> Value {
        let (reason, error) = match self {
            Self::Expired => {
                return json!({"status":"refused","reason":"base_admission_timeout"});
            }
            Self::InvalidRequest => {
                return json!({"status":"refused","reason":"invalid_forwarded_admission_request"});
            }
            Self::ProbeFailed => (
                "remote_admission_probe_failed",
                "the target cannot bound a forwarded start",
            ),
            Self::UnreadableProbe => (
                "remote_admission_probe_unreadable",
                "the target cannot bound a forwarded start: unreadable SSH admission clock sample",
            ),
        };
        json!({"status":"refused","exit_code":2,"reason":reason,"error":error})
    }
}

/// Accept only a budget within the detached admission window.
pub(super) fn seconds(value: f64) -> Option<Duration> {
    (0.0..=180.0)
        .contains(&value)
        .then(|| Duration::from_secs_f64(value))
}

/// Parse the first field of Linux's boot-relative, monotonic uptime.
fn uptime(text: &str) -> Option<Duration> {
    Duration::try_from_secs_f64(text.split_whitespace().next()?.parse().ok()?).ok()
}

/// Sample the target's suspend-aware clock before the final launch connection opens.
pub(super) fn write_clock_sample(out: &mut dyn Write) -> Result<(), String> {
    let boot = std::fs::read_to_string(BOOT_ID_PATH).map_err(|error| error.to_string())?;
    let tick = std::fs::read_to_string(UPTIME_PATH).map_err(|error| error.to_string())?;
    let tick = uptime(&tick).ok_or("target uptime is unreadable")?;
    writeln!(out, "{}\n{}", boot.trim(), tick.as_secs_f64()).map_err(|error| error.to_string())
}

/// Count from the target's own clock sample, including time spent opening the launch channel.
pub(super) fn target_remaining(value: &str) -> Option<Duration> {
    let current_boot = std::fs::read_to_string(BOOT_ID_PATH).ok()?;
    let tick = uptime(&std::fs::read_to_string(UPTIME_PATH).ok()?)?;
    target_remaining_at(value, current_boot.trim(), tick)
}

pub(super) fn target_remaining_at(
    value: &str,
    current_boot: &str,
    tick: Duration,
) -> Option<Duration> {
    let (boot, rest) = value.split_once(':')?;
    let (sample, budget) = rest.split_once(':')?;
    let sample = Duration::try_from_secs_f64(sample.parse().ok()?).ok()?;
    let budget = seconds(budget.parse().ok()?)?;
    if boot.is_empty() || boot != current_boot {
        return None;
    }
    let elapsed = tick.checked_sub(sample)?;
    budget.checked_sub(elapsed)
}

/// Leave enough time for the target to refuse an expired launch and return its receipt.
fn launch_budget(deadline: Instant) -> Result<Duration, PreparationError> {
    deadline
        .saturating_duration_since(Instant::now())
        .checked_sub(TRANSPORT_MARGIN)
        .filter(|remaining| !remaining.is_zero())
        .ok_or(PreparationError::Expired)
}

/// Bind the remaining seconds to a target sample obtained before the launch connection opens.
fn launch_payload(
    remote: &str,
    body: Option<&str>,
    step: &Value,
    original: &str,
    deadline: Instant,
    ssh: impl Fn(&str) -> Command,
) -> Result<(String, Option<String>), PreparationError> {
    let budget = launch_budget(deadline)?;
    step["env"]["PYTHONPATH"]
        .as_str()
        .filter(|source| !source.is_empty())
        .ok_or(PreparationError::InvalidRequest)?;
    let mut plan = body
        .map(serde_json::from_str::<Value>)
        .transpose()
        .map_err(|_| PreparationError::InvalidRequest)?;
    let mut shell_prefix_len = 0;
    let (probe, probe_body) = if let Some(plan) = &plan {
        if plan["steps"].as_array().map(Vec::as_slice) != Some(std::slice::from_ref(step)) {
            return Err(PreparationError::InvalidRequest);
        }
        let mut probe = plan.clone();
        probe["steps"] = json!([{"argv":["/bin/sh", "-c", CLOCK_COMMAND],
            "cwd":step["cwd"]}]);
        (remote.to_owned(), Some(probe.to_string()))
    } else {
        let begin = step["receipt"]["begin"]
            .as_str()
            .and_then(|begin| shlex::try_quote(begin).ok())
            .ok_or(PreparationError::InvalidRequest)?;
        // The receipt begins immediately after the env-file and checkout prefix.
        let marker = format!(" && printf '%s\\n' {begin} && {{ ");
        let (prefix, _) = remote
            .rsplit_once(&marker)
            .ok_or(PreparationError::InvalidRequest)?;
        shell_prefix_len = prefix.len();
        let clock = shlex::try_quote(CLOCK_COMMAND).expect("static clock command");
        (
            format!("{{ {prefix}; }} >/dev/null && /bin/sh -c {clock}"),
            None,
        )
    };
    let reply = crate::adapter::run_command_input(
        ssh(&probe),
        budget.min(PROBE_TIMEOUT),
        probe_body.as_deref(),
    );
    // The target sampled before this reply arrived. Charging the next connection to that
    // sample makes its cutoff earlier than ours even if SSH or WSL startup is slow.
    let remaining = launch_budget(deadline)?;
    let (code, bytes, _) = reply.map_err(|_| PreparationError::ProbeFailed)?;
    if code != 0 {
        return Err(PreparationError::ProbeFailed);
    }
    let sample = String::from_utf8(bytes).map_err(|_| PreparationError::UnreadableProbe)?;
    let mut lines = sample.lines();
    let boot = lines.next().ok_or(PreparationError::UnreadableProbe)?;
    let sample = lines
        .next()
        .and_then(uptime)
        .ok_or(PreparationError::UnreadableProbe)?;
    if boot.len() != 36
        || !boot
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        || lines.next().is_some()
    {
        return Err(PreparationError::UnreadableProbe);
    }
    let bound = format!(
        "{boot}:{}:{}",
        sample.as_secs_f64(),
        remaining.as_secs_f64()
    );
    if let Some(plan) = &mut plan {
        let launch = &mut plan["steps"][0];
        launch["env"][UNTIL] = json!(bound);
        launch["argv"]
            .as_array_mut()
            .ok_or(PreparationError::InvalidRequest)?
            .splice(
                ..0,
                ["/bin/sh", "-c", CHECK_AND_LAUNCH, "sh"].map(|arg| json!(arg)),
            );
        Ok((remote.into(), Some(plan.to_string())))
    } else {
        let assignment = format!("{UNTIL}={original}");
        let (prefix, launch) = remote.split_at(shell_prefix_len);
        let (before, after) = launch
            .split_once(&assignment)
            .ok_or(PreparationError::InvalidRequest)?;
        let guard = shlex::try_quote(CHECK_AND_LAUNCH).expect("static launch guard");
        Ok((
            format!("{prefix}{before}{UNTIL}={bound} /bin/sh -c {guard} sh{after}"),
            None,
        ))
    }
}

/// Forward a launch or dispose of its staging files without delaying the caller's receipt.
pub(super) fn execute(request: &Value, out: &mut dyn Write) -> Result<(), String> {
    let began = Instant::now();
    let text = |key: &str| {
        request[key]
            .as_str()
            .ok_or("invalid forwarded batch request")
    };
    let alias = text("alias")?;
    let remote = text("command")?;
    let ssh = |remote: &str| {
        let mut command = Command::new("ssh");
        command.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            "--",
            alias,
            remote,
        ]);
        command
    };
    let body = request["body"].as_str();
    let step = &request["step"];
    let Some(begin) = step["receipt"]["begin"].as_str() else {
        return crate::adapter::run_command_input(ssh(remote), Duration::from_secs(2), body)
            .map_err(|error| error.into_error_data().message.into_owned())
            .and_then(|(code, _, _)| {
                if code == 0 {
                    Ok(())
                } else {
                    Err("remote staging cleanup failed".into())
                }
            });
    };
    let end = step["receipt"]["end"]
        .as_str()
        .ok_or("missing batch receipt boundary")?;
    let run = step["env"][RUN_ID]
        .as_str()
        .filter(|run| pg_worker_core::run::record::valid_run_id(run))
        .ok_or("missing forwarded run id")?;
    let prepare = || {
        let original = step["env"][UNTIL]
            .as_str()
            .ok_or(PreparationError::InvalidRequest)?;
        let value: f64 = original
            .parse()
            .map_err(|_| PreparationError::InvalidRequest)?;
        if value.is_finite() && value <= 0.0 {
            return Err(PreparationError::Expired);
        }
        let budget = seconds(value).ok_or(PreparationError::InvalidRequest)?;
        // The parent still has to read the receipt, dispose of staging and save the origin copy.
        let deadline = began + budget.saturating_sub(Duration::from_secs(8));
        let payload = launch_payload(remote, body, step, original, deadline, ssh)?;
        Ok((payload, deadline.saturating_duration_since(Instant::now())))
    };
    let ((remote, body), budget) = match prepare() {
        Ok(prepared) => prepared,
        Err(error) => return write_receipt(out, begin, end, &error.receipt()),
    };
    forward_with(out, begin, end, run, budget, || {
        crate::adapter::run_command_input(ssh(&remote), budget, body.as_deref())
    })
}

/// Keep an uncertain attempt addressable by the identity that was sent to the destination.
fn forward_with(
    out: &mut dyn Write,
    begin: &str,
    end: &str,
    run: &str,
    budget: Duration,
    hop: impl FnOnce() -> Result<(i32, Vec<u8>, String), crate::errors::ToolError>,
) -> Result<(), String> {
    let row = if budget <= TRANSPORT_MARGIN {
        PreparationError::Expired.receipt()
    } else {
        let started = now();
        if let Ok((_, bytes, _)) = hop() {
            if valid_receipt(&String::from_utf8_lossy(&bytes), begin, end) {
                return out.write_all(&bytes).map_err(|error| error.to_string());
            }
        }
        json!({"run_id":run,"run_kind":"native-codex","status":"unknown","started":started,"receipt_outstanding":true,"batch_registration_receipt":true,
            "acknowledged_unknown":true,"reason":"remote_launch_uncertain"})
    };
    write_receipt(out, begin, end, &row)
}

/// Frame a local result for the same receipt reader as a target reply.
fn write_receipt(out: &mut dyn Write, begin: &str, end: &str, row: &Value) -> Result<(), String> {
    writeln!(out, "{begin}\n{row}\n{end}").map_err(|error| error.to_string())
}

/// Check the same unambiguous line boundaries expected by the Python receipt reader.
fn valid_receipt(text: &str, begin: &str, end: &str) -> bool {
    let lines = text.lines().collect::<Vec<_>>();
    let unique = |marker: &str| {
        let mut matches = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| **line == marker);
        let index = matches.next()?.0;
        matches.next().is_none().then_some(index)
    };
    unique(begin).zip(unique(end)).is_some_and(|(first, last)| {
        first < last
            && serde_json::from_str::<Value>(&lines[first + 1..last].join("\n")).is_ok_and(
                |record| {
                    record["status"] == "refused"
                        || record["run_id"]
                            .as_str()
                            .is_some_and(pg_worker_core::run::record::valid_run_id)
                },
            )
    })
}

#[cfg(test)]
#[path = "lane_admit_forward_tests.rs"]
mod tests;
