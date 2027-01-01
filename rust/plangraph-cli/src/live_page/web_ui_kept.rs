//! Run the browser save proof in the build jail.

use super::{proof_dir, Jail};
use pg_worker_core::host_command;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const PROOF: &str = "kept::a_save_is_kept";

/// Run the real test and all its subprocesses in one loopback-only jail.
pub(super) fn kept(jail: &mut Jail, tree: &Path) -> Result<(), String> {
    let tools = proof_dir("PLANGRAPH_UI_TOOLS")?;
    let python = proof_dir("PLANGRAPH_UI_PYTHON")?;
    let python_lib = python.join("lib");
    for file in [
        tools.join("owner_web"),
        tools.join("plangraph"),
        jail.work.join("dist/index.html"),
    ] {
        if !file.is_file() {
            return Err(format!("missing proof input {}", file.display()));
        }
    }
    jail.extra.readable.extend([tools.clone(), python]);
    jail.extra.env.extend([
        ("OWNER_WEB_KEPT_UI", jail.work.clone().into()),
        ("OWNER_WEB_KEPT_CLI", tools.join("plangraph").into()),
        ("PG_KEEPER_POLICY_BIN", tools.join("plangraph").into()),
        ("LD_LIBRARY_PATH", python_lib.into()),
        ("CARGO_MANIFEST_DIR", tree.join("rust/plangraph-cli").into()),
    ]);
    let executable = tools.join("owner_web");
    let command = |args: &[&str]| {
        let mut command = jail.command(false, &executable, args);
        pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::BUILD);
        command
    };
    let deadline = Instant::now() + Duration::from_secs(270);
    let list = |ignored| {
        let mut flags = vec!["--exact", PROOF, "--list", "--format=terse"];
        if ignored {
            flags.push("--ignored");
        }
        let output = host_command::capture_with_environment_until(&mut command(&flags), deadline)
            .map_err(|error| format!("could not list the save proof: {error}"))?;
        if !output.status.success() {
            return Err(format!("could not list the save proof: {}", output.status));
        }
        String::from_utf8(output.stdout).map_err(|_| "unreadable save proof listing".into())
    };
    require_proof(&list(false)?, &list(true)?)?;
    let status =
        host_command::stream_until(&mut command(&["--exact", PROOF, "--nocapture"]), deadline)
            .map_err(|error| format!("could not run the save proof: {error}"))?;
    if !status.success() {
        return Err(format!("{PROOF} failed ({status})"));
    }
    Ok(())
}

/// An exact run can succeed with zero tests. Require one active match before streaming it.
fn require_proof(all: &str, ignored: &str) -> Result<(), String> {
    let listing = format!("{PROOF}: test");
    if all.trim() != listing || !ignored.trim().is_empty() {
        return Err(format!("expected exactly one active {PROOF} test"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Running no tests, extra tests, or an ignored test cannot satisfy the proof.
    #[test]
    fn save_proof_requires_one_active_test() {
        let listing = format!("{PROOF}: test\n");
        assert!(require_proof(&listing, "").is_ok());
        assert!(require_proof("", "").is_err());
        assert!(require_proof(&listing.repeat(2), "").is_err());
        assert!(require_proof(&listing, &listing).is_err());
    }
}
