//! Send the last batch placement hop with the detached caller's deadline and run identity.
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

/// Count from the target's own clock sample, including time spent opening the launch channel.
pub(super) fn target_remaining(value: &str) -> Option<Duration> {
    let (boot, rest) = value.split_once(':')?;
    let (sample, budget) = rest.split_once(':')?;
    let sample = Duration::try_from_secs_f64(sample.parse().ok()?).ok()?;
    let budget = seconds(budget.parse().ok()?)?;
    let current_boot = std::fs::read_to_string(BOOT_ID_PATH).ok()?;
    if boot.is_empty() || boot != current_boot.trim() {
        return None;
    }
    let elapsed = uptime(&std::fs::read_to_string(UPTIME_PATH).ok()?)?.checked_sub(sample)?;
    budget.checked_sub(elapsed)
}

/// Bind the remaining seconds to a target sample obtained before the launch connection opens.
fn launch_payload(
    remote: &str,
    body: Option<&str>,
    original: &str,
    deadline: Instant,
    ssh: impl Fn(&str) -> Command,
) -> Option<(String, Option<String>)> {
    let probe = format!("cat {BOOT_ID_PATH} {UPTIME_PATH}");
    let probe = if body.is_some() {
        format!("{} {probe}", remote.strip_suffix(" pg-spawnd steps")?)
    } else {
        probe
    };
    let budget = deadline.saturating_duration_since(Instant::now());
    if budget <= Duration::from_secs(5) {
        return None;
    }
    let (code, bytes, _) =
        crate::adapter::run_command_input(ssh(&probe), Duration::from_secs(5), None).ok()?;
    let sample = String::from_utf8(bytes).ok()?;
    let mut lines = sample.lines();
    let boot = lines.next()?;
    let sample = uptime(lines.next()?)?;
    if code != 0
        || boot.len() != 36
        || !boot
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        || lines.next().is_some()
    {
        return None;
    }
    // The target sampled before this reply arrived. Charging the next connection to that
    // sample makes its cutoff earlier than ours even if SSH or WSL startup is slow.
    let remaining = deadline
        .checked_duration_since(Instant::now())?
        .checked_sub(TRANSPORT_MARGIN)?;
    let bound = format!(
        "{boot}:{}:{}",
        sample.as_secs_f64(),
        remaining.as_secs_f64()
    );
    if let Some(body) = body {
        let mut plan: Value = serde_json::from_str(body).ok()?;
        let value = plan.pointer_mut(&format!("/steps/0/env/{UNTIL}"))?;
        if *value != original {
            return None;
        }
        *value = json!(bound);
        Some((remote.into(), Some(plan.to_string())))
    } else {
        let assignment = format!("{UNTIL}={original}");
        let (before, after) = remote.split_once(&assignment)?;
        Some((format!("{before}{UNTIL}={bound}{after}"), None))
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
    // The parent still has to read the receipt, dispose of staging and save the origin copy.
    let deadline = |budget: Duration| began + budget.saturating_sub(Duration::from_secs(8));
    let prepared = step["env"][UNTIL].as_str().and_then(|original| {
        let deadline = deadline(seconds(original.parse().ok()?)?);
        let payload = launch_payload(remote, body, original, deadline, ssh)?;
        Some((payload, deadline.saturating_duration_since(Instant::now())))
    });
    let budget = prepared
        .as_ref()
        .map(|(_, budget)| *budget)
        .unwrap_or_default();
    forward_with(out, begin, end, run, budget, || {
        let ((remote, body), _) = prepared.expect("launch payload within the SSH budget");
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
    let row = if budget <= Duration::from_secs(5) {
        json!({"run_id":run,"status":"refused","reason":"base_admission_timeout"})
    } else {
        if let Ok((_, bytes, _)) = hop() {
            if valid_receipt(&String::from_utf8_lossy(&bytes), begin, end) {
                return out.write_all(&bytes).map_err(|error| error.to_string());
            }
        }
        json!({"run_id":run,"run_kind":"native-codex","status":"unknown","started":null,"receipt_outstanding":true,"batch_registration_receipt":true,
            "acknowledged_unknown":true,"reason":"remote_launch_uncertain"})
    };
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
                    record["run_id"]
                        .as_str()
                        .is_some_and(pg_worker_core::run::record::valid_run_id)
                },
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Staging that spent the deadline never sends the writer launch.
    #[test]
    fn an_elapsed_forward_deadline_does_not_contact_the_target() {
        let mut output = Vec::new();
        forward_with(
            &mut output,
            "BEGIN",
            "END",
            "run-fixture",
            Duration::ZERO,
            || panic!("an expired launch reached SSH"),
        )
        .unwrap();
        assert!(String::from_utf8(output)
            .unwrap()
            .contains("\"status\":\"refused\""));
    }

    /// A missing reply keeps the run ID sent in the request.
    #[test]
    fn an_unreadable_forward_receipt_keeps_the_target_identity() {
        let mut output = Vec::new();
        forward_with(
            &mut output,
            "BEGIN",
            "END",
            "run-fixture",
            Duration::from_secs(10),
            || Ok((255, b"BEGIN\n".to_vec(), String::new())),
        )
        .unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(valid_receipt(&output, "BEGIN", "END"));
        let row: Value = serde_json::from_str(output.lines().nth(1).unwrap()).unwrap();
        assert_eq!(row["run_id"], "run-fixture");
        assert_eq!(row["receipt_outstanding"], true);
    }

    /// The WSL relay samples the guest and puts the bound budget in its step environment.
    #[cfg(unix)]
    #[test]
    fn wsl_forward_binds_the_guest_clock_sample() {
        let remote =
            "wsl.exe --distribution fixture --exec /usr/bin/env PATH=/usr/bin pg-spawnd steps";
        let body =
            json!({"cwd":"/fixture","steps":[{"env":{(UNTIL):"90"},"argv":["spawn"]}]}).to_string();
        let (command, body) = launch_payload(remote, Some(&body), "90", Instant::now() + Duration::from_secs(90), |probe| {
            assert_eq!(probe, format!("wsl.exe --distribution fixture --exec /usr/bin/env PATH=/usr/bin cat {BOOT_ID_PATH} {UPTIME_PATH}"));
            let mut reply = Command::new("printf");
            reply.args(["%s\n", "00000000-0000-0000-0000-000000000000", "12.34 2.34"]);
            reply
        }).unwrap();
        assert_eq!(command, remote);
        let plan: Value = serde_json::from_str(&body.unwrap()).unwrap();
        assert_eq!(plan["cwd"], "/fixture");
        assert_eq!(plan["steps"][0]["argv"], json!(["spawn"]));
        let remaining = plan["steps"][0]["env"][UNTIL]
            .as_str()
            .unwrap()
            .strip_prefix("00000000-0000-0000-0000-000000000000:12.34:")
            .unwrap();
        assert!((80.0..88.0).contains(&remaining.parse::<f64>().unwrap()));
    }
}
