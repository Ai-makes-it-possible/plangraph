//! CLI bridge for both check/write and the spawner's in-memory registry callers.

use crate::host_projection as projection;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;

/// Run the fleet-sync projection command with the normal config directory fallback.
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    match execute(args, io::stdin().lock(), &mut io::stdout().lock()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

/// Accept an explicit registry path or stdin, and keep the output directory independent.
fn execute(
    args: impl IntoIterator<Item = OsString>,
    input: impl io::Read,
    out: &mut impl Write,
) -> Result<i32, Box<dyn std::error::Error>> {
    let mut args = args.into_iter();
    let mode = args
        .next()
        .ok_or("genconfig requires check, write, generate, or sources")?;
    let mode = mode.to_str().ok_or("invalid genconfig operation")?;
    if mode == "generate" {
        if args.next().is_some() {
            return Err("genconfig generate takes JSON on stdin".into());
        }
        let registry = projection::read_registry(input)?;
        serde_json::to_writer(out, &projection::generate(&registry)?)?;
        return Ok(0);
    }
    if !matches!(mode, "check" | "write" | "sources") {
        return Err("genconfig requires check, write, generate, or sources".into());
    }
    let mut directory = None;
    let mut registry = None;
    while let Some(flag) = args.next() {
        let target = match flag.to_str() {
            Some("--directory") => &mut directory,
            Some("--registry") => &mut registry,
            _ => return Err("invalid genconfig option".into()),
        };
        let value = args.next().ok_or("genconfig option requires a path")?;
        *target = Some(PathBuf::from(value));
    }
    let directory = match directory {
        Some(path) => path,
        None => projection::config_dir(&std::env::home_dir().unwrap_or_default()),
    };
    let registry = registry.unwrap_or_else(|| directory.join("hosts.json"));
    let data = if registry == std::path::Path::new("-") {
        projection::read_registry(input)?
    } else {
        projection::read_file(&registry)?
    };
    if mode == "sources" {
        serde_json::to_writer(out, &projection::remote_sources(&data)?)?;
        return Ok(0);
    }
    let write = mode == "write";
    let changed = projection::sync(&data, &directory, write)?;
    projection::report(&changed, out)?;
    Ok(i32::from(!write && !changed.is_empty()))
}
