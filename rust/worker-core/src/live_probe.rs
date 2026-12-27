//! Trusted probe specifications are argv, never shell text. Evidence must come
//! from the runner's protected journal, not an item's author-supplied payload.
use crate::{redact::redact, run::chain_record::GoalAnswer};
use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_AGE: u64 = 86400;
const OUTPUT_CAP: u64 = 65536;
fn timeout() -> u64 {
    30
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub command: Vec<String>,
    pub expected: String,
    #[serde(default = "timeout")]
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRecord {
    pub item: String,
    pub spec: Spec,
    pub at: u64,
    pub passed: bool,
}

pub fn close_gate(
    kind: &str,
    item: &str,
    spec: Option<&Spec>,
    records: &[ResultRecord],
    now: u64,
) -> Result<(), String> {
    if kind != "feature" {
        return Ok(());
    }
    let spec = spec.ok_or("feature requires live_probe")?;
    validate(spec)?;
    // Select latest for the item, not latest passing or latest matching spec.
    let record = records
        .iter()
        .enumerate()
        .filter(|(_, r)| r.item == item)
        .max_by_key(|(i, r)| (r.at, *i))
        .map(|(_, r)| r)
        .ok_or("feature requires probe evidence")?;
    if !record.passed || record.spec != *spec || record.at > now || now - record.at > MAX_AGE {
        return Err("latest probe must pass, match current spec, and be <=24h old".into());
    }
    Ok(())
}

/// Bound the literal output and require argv to name one executable with a deadline.
fn validate(spec: &Spec) -> Result<(), String> {
    if spec.command.is_empty()
        || !std::path::Path::new(&spec.command[0]).is_absolute()
        || spec.timeout_secs == 0
        || spec.timeout_secs > 300
        || spec.expected.len() as u64 > OUTPUT_CAP
    {
        return Err("probe requires absolute executable, 1..300s timeout, <=64KiB expected".into());
    }
    Ok(())
}

/// Adapt the shared executor to the legacy boolean journal.
pub fn run(item: &str, spec: &Spec, now: u64) -> Result<ResultRecord, String> {
    let passed = validate(spec).and_then(|()| execute(spec, false)) == Ok(GoalAnswer::Passed);
    Ok(ResultRecord {
        item: item.into(),
        spec: spec.clone(),
        at: now,
        passed,
    })
}

/// Execute a validated receipt program and classify the complete, literal stdout.
pub fn run_bound(spec: &Spec) -> GoalAnswer {
    if validate(spec).is_err() {
        return GoalAnswer::Unclear;
    }
    let Some(program) = std::path::Path::new(&spec.command[0])
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
    else {
        return GoalAnswer::Unclear;
    };
    // The executable directory comes from the verified receipt. Validate the reviewed
    // program name and its arguments without treating the resolved directory as template data.
    let argv = std::iter::once(program).chain(spec.command[1..].iter().map(String::as_str));
    if !bound_template_is_safe(argv, &spec.expected) {
        return GoalAnswer::Unclear;
    }
    execute(spec, true).unwrap_or(GoalAnswer::Unclear)
}

/// Refuse reviewed argv or expected output that would require redaction.
pub fn bound_template_is_safe<'a>(argv: impl IntoIterator<Item = &'a str>, expected: &str) -> bool {
    let args: Vec<_> = argv.into_iter().collect();
    let joined = args.join(" ");
    !args.is_empty()
        && args
            .iter()
            .all(|arg| !arg.contains('\0') && redact(arg) == *arg)
        && redact(&joined) == joined
        && redact(expected) == expected
}

/// Reuse the same process cleanup for the boolean journal and the receipt-bound check.
fn execute(spec: &Spec, bound: bool) -> Result<GoalAnswer, String> {
    // File-backed output avoids pipe deadlock and the read is always bounded.
    let mut output = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut command = Command::new(&spec.command[0]);
    command
        .args(&spec.command[1..])
        .stdin(Stdio::null())
        .stdout(output.try_clone().map_err(|e| e.to_string())?)
        .stderr(Stdio::null());
    if bound {
        command.env_clear();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let Ok(mut child) = command.spawn() else {
        return Ok(GoalAnswer::Unclear);
    };
    let start = Instant::now();
    let exited = loop {
        if start.elapsed() >= Duration::from_secs(spec.timeout_secs)
            || (bound && output.metadata().is_ok_and(|meta| meta.len() > OUTPUT_CAP))
        {
            break None;
        }
        // WNOWAIT observes exit without reaping: the group ID remains reserved
        // until cleanup has signalled the group and wait() reaps its leader.
        #[cfg(unix)]
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let rc = libc::waitid(
                libc::P_PID,
                child.id(),
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            );
            if rc != 0 {
                break None;
            }
            if info.si_pid() != 0 {
                break Some(info.si_code == libc::CLD_EXITED && info.si_status() == 0);
            }
        }
        #[cfg(not(unix))]
        match child.try_wait() {
            Ok(Some(status)) => break Some(status.success()),
            Ok(None) => {}
            Err(_) => break None,
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
    let Some(success) = exited else {
        return Ok(GoalAnswer::Unclear);
    };
    use std::io::{Read, Seek, SeekFrom};
    output.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let cap = if bound {
        OUTPUT_CAP
    } else {
        spec.expected.len() as u64
    };
    output
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bound && (bytes.len() as u64 > cap || std::str::from_utf8(&bytes).is_err()) {
        return Ok(GoalAnswer::Unclear);
    }
    Ok(if success && bytes == spec.expected.as_bytes() {
        GoalAnswer::Passed
    } else {
        GoalAnswer::Failed
    })
}
