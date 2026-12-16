use super::{repo_root, runtime_paths::plangraph_binary, test_python};
use pg_worker_core::cargo_build_target::{BUILD_MOUNTS, PIN_ENV};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

/// Run fast checks with the pool owned by the test fixture.
pub(super) fn fast_checks_with_fixture_target(target: &Path) -> Command {
    let mut command = Command::new(plangraph_binary());
    command
        .env_remove(PIN_ENV)
        .env_remove(BUILD_MOUNTS)
        .env(
            "FIXTURE_POLICY_PYTHON",
            test_python::command().get_program(),
        )
        .env("PLANGRAPH_CARGO_TARGET_DIR", target);
    command
}

/// Run in a child so the remapped environment does not affect parallel tests.
#[test]
fn fast_checks_uses_remapped_paths() {
    const REMAPPED_ROOT: &str = "PG_FAST_CHECK_TEST_REMAPPED_ROOT";
    if let Some(root) = env::var_os(REMAPPED_ROOT).map(PathBuf::from) {
        assert_eq!(repo_root().canonicalize().unwrap(), root);
        assert_eq!(plangraph_binary(), root.join("archive-plangraph"));
        return;
    }

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let manifest = root.join("rust/plangraph-cli");
    std::fs::create_dir_all(&manifest).unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "paths::fast_checks_uses_remapped_paths"])
        .env(REMAPPED_ROOT, &root)
        .env("CARGO_MANIFEST_DIR", manifest)
        .env("CARGO_BIN_EXE_plangraph", root.join("compile-plangraph"))
        .env("NEXTEST_BIN_EXE_plangraph", root.join("archive-plangraph"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}
