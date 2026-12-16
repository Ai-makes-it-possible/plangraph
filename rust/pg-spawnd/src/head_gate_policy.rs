//! Prepare the checkout's language-policy executable with the gate's existing Cargo lease.
use serde_json::Value;
use std::{fs, path::Path, process::Command, time::Duration};

pub(super) const MANIFEST: &str = "rust/pg-policy/Cargo.toml";

/// Build and stage the Cargo-reported executable before invoking the policy wrapper.
pub(super) fn build(cargo: &mut Command, cwd: &Path) -> Result<tempfile::TempPath, String> {
    pg_worker_core::rust_build::configure_policy_probe(cargo);
    let output = pg_worker_core::host_command::capture(
        cargo.current_dir(cwd).args([
            "build",
            "--quiet",
            "--locked",
            "--manifest-path",
            MANIFEST,
            "--bin",
            "pg-policy",
            "--message-format=json",
        ]),
        Duration::from_secs(540),
    )
    .map_err(|e| format!("build pg-policy: {e}"))?;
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
            "build pg-policy ({}):\n{diagnostics}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let executable = messages()
        .find(|row| {
            row["reason"] == "compiler-artifact"
                && row["target"]["name"] == "pg-policy"
                && row["target"]["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin"))
                && row["executable"].is_string()
        })
        .ok_or("Cargo did not report the pg-policy executable")?;
    let source = Path::new(
        executable["executable"]
            .as_str()
            .expect("checked executable"),
    );
    let staged = tempfile::Builder::new()
        .prefix("head-gate-policy-")
        .suffix(std::env::consts::EXE_SUFFIX)
        .tempfile()
        .map_err(|e| format!("stage pg-policy: {e}"))?
        .into_temp_path();
    fs::copy(source, &staged).map_err(|e| format!("stage pg-policy: {e}"))?;
    Ok(staged)
}
