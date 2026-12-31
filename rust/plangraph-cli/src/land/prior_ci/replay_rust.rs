//! The nextest launch of one Rust replay check.

use super::Check;
use crate::ci_watch::train_reds;
use std::{path::Path, process::Command};

/// The nextest command for one binary: only its package and its own test target are built.
#[cfg(test)]
pub(super) fn nextest_command(
    manifest: &str,
    package: &str,
    binary: &str,
    filter: &str,
) -> Command {
    command("cargo", manifest, package, binary, filter)
}

fn command(program: &str, manifest: &str, package: &str, binary: &str, filter: &str) -> Command {
    let target: Vec<&str> = match binary.split_once("::") {
        None => vec!["--lib"],
        Some((_, rest)) => match rest.strip_prefix("bin/") {
            Some(bin) => vec!["--bin", bin],
            None => vec!["--test", rest],
        },
    };
    let mut cmd = Command::new(program);
    cmd.args(["nextest", "run", "--manifest-path", manifest, "-p", package])
        .args(target)
        .args([
            "--no-tests=fail",
            "--status-level=pass",
            "--retries=0",
            "-E",
            filter,
        ]);
    cmd
}

/// The launch of a Rust case or a whole Rust target in the package of the checkout that owns it.
pub(super) fn launch(checkout: &Path, check: &Check, program: &str) -> Result<Command, String> {
    let (binary, filter) = match check {
        Check::Rust(selector) if train_reds::rust_case(selector).is_some() => {
            let (binary, test) = selector.split_once(' ').unwrap();
            (binary, format!("binary_id(={binary}) & test(={test})"))
        }
        Check::Target(binary) if train_reds::rust_case(&format!("{binary} _")).is_some() => {
            (binary.as_str(), format!("binary_id(={binary})"))
        }
        _ => return Err("prior CI: invalid replay selector".into()),
    };
    let package = binary.split("::").next().unwrap_or(binary);
    let manifest = crate::fast_check_packages::packages(checkout, &[], true, false)?
        .into_iter()
        .find(|entry| entry.name == package)
        .ok_or_else(|| format!("prior CI: no Cargo manifest for {package}"))?
        .manifest;
    Ok(command(program, &manifest, package, binary, &filter))
}
