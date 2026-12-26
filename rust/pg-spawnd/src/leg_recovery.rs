//! One explicit provider check with independent, atomically published evidence.
use crate::{adapter, leg_state};
use serde_json::Value;
use std::{ffi::OsString, io::Write, time::Duration};

const RESULT: &str = "plangraph/leg-state.sqlite";
const USAGE: &str = "probe --leg ID --despite-limit [--timeout SECONDS] [--json]";

struct Options<'a> {
    state: Option<&'a str>,
    leg: &'a str,
    deadline: Duration,
    json: bool,
    forwarded: Vec<OsString>,
}

/// Validate one local leg and pass only ordinary probe flags to the existing launcher.
fn arguments(args: &[OsString]) -> Result<Options<'_>, String> {
    let words = args
        .iter()
        .map(|arg| arg.to_str().ok_or(USAGE))
        .collect::<Result<Vec<_>, _>>()?;
    let (state, flags) = match words.as_slice() {
        ["--state", state, "probe", flags @ ..] => (Some(*state), flags),
        [flag, "probe", flags @ ..] if flag.starts_with("--state=") => {
            (flag.strip_prefix("--state="), flags)
        }
        ["probe", flags @ ..] => (None, flags),
        _ => return Err(USAGE.into()),
    };
    let mut iter = flags.iter().copied();
    let mut leg = None;
    let mut json = false;
    let mut despite = false;
    let mut seconds = None;
    while let Some(arg) = iter.next() {
        match arg {
            "--leg" if leg.is_none() => {
                leg = Some(
                    iter.next()
                        .filter(|id| {
                            !id.is_empty()
                                && !id.starts_with('-')
                                && id
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                        })
                        .ok_or(USAGE)?,
                );
            }
            "--timeout" if seconds.is_none() => {
                seconds = Some(
                    iter.next()
                        .and_then(|value| value.parse::<f64>().ok())
                        .filter(|n| n.is_finite() && *n > 0.)
                        .ok_or(USAGE)?,
                );
            }
            "--json" if !json => json = true,
            "--despite-limit" if !despite => despite = true,
            _ => return Err(USAGE.into()),
        }
    }
    let leg = leg.filter(|_| despite).ok_or(USAGE)?;
    let timeout = seconds.unwrap_or(180.);
    let deadline = Duration::try_from_secs_f64(timeout + 30.).map_err(|_| USAGE)?;
    let forwarded = vec![
        "probe".into(),
        "--leg".into(),
        leg.into(),
        "--timeout".into(),
        timeout.to_string().into(),
        "--json".into(),
    ];
    Ok(Options {
        state,
        leg,
        deadline,
        json,
        forwarded,
    })
}

/// Reserve a single call, run the normal named probe against a private result store, and import its evidence.
pub(crate) fn run(args: &[OsString], out: &mut dyn Write) -> Result<i32, String> {
    let Options {
        state,
        leg,
        deadline,
        json,
        forwarded,
    } = arguments(args)?;
    let state = crate::state::resolve_state(state, |name| std::env::var_os(name))?;
    let mut db = leg_state::open(&state)?;
    let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut cmd = adapter::command(false).map_err(message)?;
    // Keep the usual harness executable, config and credentials. The legacy probe writes only
    // its own observation to a disposable state home so a fallback cannot alter a live booking.
    cmd.arg("--state")
        .arg(&state)
        .args(forwarded)
        .env("XDG_STATE_HOME", scratch.path());
    let reservation = leg_state::reserve(&mut db, leg, pg_worker_core::run::finalize::now())?;
    let (code, bytes, stderr) =
        adapter::run_command(pg_worker_core::priority::agent(cmd), deadline).map_err(message)?;
    if !matches!(code, 0 | 1 | 3) {
        return Err(format!("probe adapter exited {code}: {stderr}"));
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid probe response")?;
    let Some([report]) = result["probes"].as_array().map(Vec::as_slice) else {
        return Err("probe did not report the selected leg".into());
    };
    if report["id"] != leg {
        return Err("probe reported a different leg".into());
    }
    let ok = code == 0 && result["ok"] == true && report["ok"] == true;
    let observed = scratch.path().join(RESULT);
    if ok || observed.exists() {
        leg_state::finish(&mut db, &observed, reservation, ok)
            .map_err(|e| format!("could not book probe evidence for {leg}: {e}"))?;
    }
    if json {
        writeln!(out, "{result}").map_err(|e| e.to_string())?;
    } else {
        writeln!(
            out,
            "{leg} ok={ok} {}",
            report["reason"].as_str().unwrap_or_default()
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(if ok {
        0
    } else if code == 3 {
        3
    } else {
        1
    })
}

/// Turn an adapter refusal into the installed CLI's message.
fn message(error: crate::errors::ToolError) -> String {
    error.into_error_data().message.into_owned()
}
