//! The launch of one failed doc test.

use std::{path::Path, process::Command};

/// `cargo test --doc -p PACKAGE -- --exact NAME` in the package of the checkout that owns it.
pub(super) fn launch(checkout: &Path, selector: &str, program: &str) -> Result<Command, String> {
    let (package, name) = selector
        .split_once(' ')
        .ok_or("prior CI: invalid replay selector")?;
    let manifest = crate::fast_check_packages::packages(checkout, &[], true, false)?
        .into_iter()
        .find(|entry| entry.name == package)
        .ok_or_else(|| format!("prior CI: no Cargo manifest for {package}"))?
        .manifest;
    let mut cmd = Command::new(program);
    cmd.args([
        "test",
        "--locked",
        "--manifest-path",
        &manifest,
        "-p",
        package,
        "--doc",
    ])
    .args(["--", "--exact", name]);
    Ok(cmd)
}
