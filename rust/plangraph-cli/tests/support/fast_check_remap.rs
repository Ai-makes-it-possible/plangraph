use pg_worker_core::executable_test_support::write_ready_script;
use std::{env, path::PathBuf, process::Command};

/// Run a fixture with nextest's relocated paths without changing the parent test environment.
pub(super) fn check(test: &str, child_check: impl FnOnce(PathBuf)) {
    const ROOT: &str = "PG_FAST_CHECK_REMAP_ROOT";
    if let Some(root) = env::var_os(ROOT) {
        child_check(root.into());
        return;
    }

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let manifest = root.join("rust/plangraph-cli");
    std::fs::create_dir_all(&manifest).unwrap();
    let cli = write_ready_script(&root, "archive-plangraph", "#!/bin/sh\npwd -P\n");
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", test])
        .env(ROOT, &root)
        .env("CARGO_MANIFEST_DIR", manifest)
        .env("NEXTEST_BIN_EXE_plangraph", cli)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

use super::test_python::cargo_manifest;

/// The extracted fixture uses both the relocated binary and the relocated manifest.
#[test]
fn relocated_fast_check_uses_the_runner_paths() {
    check(
        "remap::relocated_fast_check_uses_the_runner_paths",
        |root| {
            assert_eq!(
                super::runtime_paths::plangraph_binary(),
                root.join("archive-plangraph")
            );
            assert_eq!(
                cargo_manifest::manifest_dir(),
                root.join("rust/plangraph-cli")
            );
        },
    );
}
