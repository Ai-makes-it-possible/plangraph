//! Inspect compatibility selectors before delegating a command that can launch a child.

use crate::{
    dispatch_transport,
    run_query_cli::{duration, seconds},
};
use std::{ffi::OsString, time::Duration};

pub(crate) fn command(args: &[OsString]) -> Option<&str> {
    parts(args).1.first()?.to_str()
}

pub(crate) fn require_utf8(args: &[OsString]) -> Result<(), String> {
    if args.iter().any(|arg| arg.to_str().is_none()) {
        return Err("non-UTF-8 argument".into());
    }
    Ok(())
}

pub(crate) fn parts(args: &[OsString]) -> (Option<&str>, &[OsString]) {
    let mut state = None;
    let mut rest = args;
    while let Some((flag, tail)) = rest.split_first() {
        let Some(flag) = flag.to_str() else { break };
        let (name, value) = option(flag);
        if !matches!(name, "--s" | "--st" | "--sta" | "--stat" | "--state") {
            break;
        }
        if let Some(value) = value {
            state = Some(value);
            rest = tail;
        } else if let Some((value, tail)) = tail.split_first() {
            state = value.to_str();
            rest = tail;
        } else {
            return (state, &[]);
        }
    }
    (state, rest)
}

fn option(flag: &str) -> (&str, Option<&str>) {
    flag.split_once('=')
        .map_or((flag, None), |(key, value)| (key, Some(value)))
}

fn check_pins(state: Option<&str>, pins: &[&str]) -> Result<(), String> {
    if pins.is_empty() {
        return Ok(());
    }
    let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
    dispatch_transport::compatibility_pins(&state, pins)
        .map_err(|error| error.into_error_data().message.into_owned())
}

pub(crate) struct SpawnOptions<'a> {
    pub(crate) forwarded: Vec<OsString>,
    pub(crate) state: Option<&'a str>,
    pub(crate) wait: Duration,
    pub(crate) review: bool,
}

/// Extract the wait budget and check leg and model pins, including argparse prefixes.
pub(crate) fn spawn_options(args: &[OsString]) -> Result<SpawnOptions<'_>, String> {
    require_utf8(args)?;
    let (state, command) = parts(args);
    let tail = command.get(1..).unwrap_or_default();
    let mut forwarded = args[..args.len() - tail.len()].to_vec();
    let mut wait: f64 = 0.0;
    let mut role = None;
    let mut seats = false;
    let mut pins = Vec::new();
    let mut flags = tail.iter().peekable();
    while let Some(arg) = flags.next() {
        if arg == "--" {
            forwarded.push(arg.clone());
            forwarded.extend(flags.cloned());
            break;
        }
        if let Some(flag) = arg.to_str() {
            let (name, supplied) = option(flag);
            match name {
                "--wa" | "--wai" | "--wait" => {
                    wait = seconds(
                        supplied
                            .or_else(|| flags.next()?.to_str())
                            .ok_or("missing --wait value")?,
                    )?;
                    continue;
                }
                "--ro" | "--rol" | "--role" => role = supplied.or_else(|| flags.peek()?.to_str()),
                "--m" | "--mo" | "--mod" | "--mode" | "--model" | "--leg" => {
                    pins.extend(supplied.or_else(|| flags.peek()?.to_str()));
                }
                "--s" | "--se" | "--sea" | "--seat" | "--seats" => seats = true,
                _ => {}
            }
        }
        forwarded.push(arg.clone());
    }
    check_pins(state, &pins)?;
    Ok(SpawnOptions {
        forwarded,
        state,
        wait: duration(wait.max(0.0))?,
        review: seats || role == Some("review"),
    })
}

pub(crate) fn probe_options(args: &[OsString]) -> Result<Vec<OsString>, String> {
    require_utf8(args)?;
    let (state, command) = parts(args);
    let tail = command.get(1..).unwrap_or_default();
    let mut forwarded = args[..args.len() - tail.len()].to_vec();
    let mut flags = tail.iter().peekable();
    let mut pins = Vec::new();
    let mut writers = false;
    while let Some(arg) = flags.next() {
        if arg == "--" {
            forwarded.push(arg.clone());
            forwarded.extend(flags.cloned());
            break;
        }
        if let Some(flag) = arg.to_str() {
            let (name, supplied) = option(flag);
            if matches!(name, "--l" | "--le" | "--leg") {
                pins.extend(supplied.or_else(|| flags.peek()?.to_str()));
            } else if name.len() > "--all-".len() && "--all-reviewers".starts_with(name) {
                if !crate::dispatch_probe::bundled_scope() {
                    return Err(crate::dispatch_probe::review_sweep_refused()
                        .into_error_data()
                        .message
                        .into_owned());
                }
            } else if name.len() > "--all-".len() && "--all-writers".starts_with(name) {
                if supplied.is_some() {
                    return Err("--all-writers does not take a value".into());
                }
                if !crate::dispatch_probe::bundled_scope() {
                    writers = true;
                    continue;
                }
            }
        }
        forwarded.push(arg.clone());
    }
    check_pins(state, &pins)?;
    if writers {
        let state = crate::state::resolve_state(state, |key| std::env::var_os(key))?;
        let legs = crate::dispatch_probe::writer_pins(&state, &pins)
            .map_err(|error| error.into_error_data().message.into_owned())?
            .into_iter()
            .map(|leg| OsString::from(format!("--leg={leg}")));
        let end = forwarded
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(forwarded.len());
        forwarded.splice(end..end, legs);
    }
    Ok(forwarded)
}
