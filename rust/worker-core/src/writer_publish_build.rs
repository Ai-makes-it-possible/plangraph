//! Build one binary of a manifest and stage a private copy that is certain to be this build.
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// How often a staged copy is taken again when the shared target changed under the build.
const ATTEMPTS: usize = 3;

/// What one Cargo run reports for the binary.
struct Built {
    executable: PathBuf,
    fresh: bool,
}

/// Build one binary of a manifest and stage a private copy of the executable Cargo reports.
///
/// The target is shared, and Cargo gives up its lock when it ends, so another build of a different
/// revision can replace the executable before it is copied. The copy therefore counts only when a
/// second run of the same command finds the unit up to date and names the same executable: the
/// output was then still the one of this build at that moment. Otherwise the copy is taken again.
pub(crate) fn build_bin(
    cargo: &mut Command,
    cwd: &Path,
    manifest: &str,
    bin: &str,
    stage: Option<&Path>,
) -> Result<tempfile::TempPath, String> {
    crate::rust_build::configure_policy_probe(cargo);
    cargo.current_dir(cwd).args([
        "build",
        "--quiet",
        "--locked",
        "--manifest-path",
        manifest,
        "--bin",
        bin,
        "--message-format=json",
    ]);
    for _ in 0..ATTEMPTS {
        let built = run(cargo, bin)?;
        let copy = super::stage_executable(&built.executable, stage)
            .map_err(|e| format!("stage {bin}: {e}"))?;
        let again = run(cargo, bin)?;
        if again.fresh && again.executable == built.executable {
            return Ok(copy);
        }
    }
    Err(format!(
        "build {bin}: the shared target changed under the build {ATTEMPTS} times"
    ))
}

/// Run the prepared build command and find the executable it reports.
fn run(cargo: &mut Command, bin: &str) -> Result<Built, String> {
    // The clock counts a build that stands still, not the wait for the lease or the compiling.
    let output = crate::build_clock::run(cargo, crate::build_clock::IDLE, crate::build_clock::HARD)
        .map_err(|e| format!("build {bin}: {e}"))?;
    let messages = || {
        output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
    };
    if !output.status.success() {
        let diagnostics: String = messages()
            .filter(|row| row["reason"] == "compiler-message")
            .filter_map(|row| row["message"]["rendered"].as_str().map(str::to_owned))
            .collect();
        return Err(format!(
            "build {bin} ({}):\n{diagnostics}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let row = messages()
        .find(|row| {
            row["reason"] == "compiler-artifact"
                && row["target"]["name"] == bin
                && row["target"]["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
                && row["executable"].is_string()
        })
        .ok_or_else(|| format!("Cargo did not report the {bin} executable"))?;
    Ok(Built {
        executable: PathBuf::from(row["executable"].as_str().expect("checked executable")),
        fresh: row["fresh"] == true,
    })
}

#[cfg(all(test, unix))]
#[path = "writer_publish_build_tests.rs"]
mod tests;
