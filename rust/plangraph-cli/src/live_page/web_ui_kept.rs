//! Run the browser save proof in the build jail.

use super::{proof_dir, Jail};
use std::{path::Path, time::Duration};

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
    let mut command = jail.command(
        false,
        &executable,
        &["--exact", "kept::a_save_is_kept", "--nocapture"],
    );
    pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::BUILD);
    let found = pg_worker_core::host_command::capture_task(&mut command, Duration::from_secs(270))
        .map_err(|error| format!("could not run the save proof: {error}"))?;
    let stdout = String::from_utf8_lossy(&found.stdout);
    print!("{stdout}");
    eprint!("{}", String::from_utf8_lossy(&found.stderr));
    if !found.status.success() {
        return Err(format!("kept::a_save_is_kept failed ({})", found.status));
    }
    if !stdout
        .lines()
        .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;"))
    {
        return Err("expected exactly one passing kept::a_save_is_kept test".into());
    }
    Ok(())
}
