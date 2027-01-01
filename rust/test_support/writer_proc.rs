//! A controlled idle processor sample for tests that use writer admission.

use super::cargo_manifest::manifest_dir;

/// Give the child the same idle load and pressure regardless of the runner.
pub fn idle(command: &mut std::process::Command) -> &mut std::process::Command {
    command.env(
        "PLANGRAPH_PROC_ROOT",
        manifest_dir().join("../test_support/idle_proc"),
    )
}
