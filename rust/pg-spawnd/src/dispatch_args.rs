//! Inspect compatibility selectors before delegating a command that can launch a child.

use crate::{
    dispatch_transport,
    run_query_cli::{duration, seconds},
};
use std::{ffi::OsString, time::Duration};

pub(crate) fn command(args: &[OsString]) -> Option<&str> {
    parts(args).1.first()?.to_str()
}

pub(crate) fn parts(args: &[OsString]) -> (Option<&str>, &[OsString]) {
    let Some(flag) = args.first().and_then(|arg| arg.to_str()) else {
        return (None, args);
    };
    let (name, value) = option(flag);
    if !matches!(name, "--s" | "--st" | "--sta" | "--stat" | "--state") {
        return (None, args);
    }
    match value {
        Some(value) => (Some(value), &args[1..]),
        None => (
            args.get(1).and_then(|arg| arg.to_str()),
            args.get(2..).unwrap_or_default(),
        ),
    }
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

pub(crate) fn probe_pins(args: &[OsString]) -> Result<(), String> {
    let (state, command) = parts(args);
    let mut flags = command.iter().skip(1).peekable();
    let mut pins = Vec::new();
    while let Some(arg) = flags.next() {
        let Some(flag) = arg.to_str() else { continue };
        if flag == "--" {
            break;
        }
        let (name, supplied) = option(flag);
        if matches!(name, "--l" | "--le" | "--leg") {
            pins.extend(supplied.or_else(|| flags.peek()?.to_str()));
        }
    }
    check_pins(state, &pins)
}
