//! Run embedded Keeper tests in an isolated interpreter.
#[path = "../../../../../test_support/keeper_postgres.rs"]
pub(in crate::keeper_policy::refresh_preview) mod keeper_postgres;

use crate::keeper_policy::refresh_preview::{shared_library, Python};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run Git in an isolated fixture checkout and return its trimmed output.
pub(in crate::keeper_policy::refresh_preview) fn git(repo: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Run an embedded-interpreter test by its defining module and name.
pub(in crate::keeper_policy::refresh_preview) fn interpreter_for(
    module_path: &str,
    name: &str,
) -> Option<Python> {
    interpreter_with(module_path, name, |_| ())
}

/// Hold fixture resources returned by the optional child setup until the child exits.
pub(in crate::keeper_policy::refresh_preview) fn interpreter_with<T>(
    module_path: &str,
    name: &str,
    prepare_child: impl FnOnce(&mut Command) -> T,
) -> Option<Python> {
    const CHILD: &str = "PG_KEEPER_BOOTSTRAP_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module_path.split_once("::").unwrap();
        let selector = format!("{module}::{name}");
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", &selector, "--nocapture"])
            .env(CHILD, "1");
        let _fixture = prepare_child(&mut child);
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success()
                && stdout
                    .lines()
                    .any(|line| line.starts_with("test result: ok. 1 passed;")),
            "{selector}\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return None;
    }
    let command = crate::test_python::command();
    let interpreter = PathBuf::from(command.get_program());
    let py = Python::new(&shared_library(&interpreter).unwrap(), &interpreter).unwrap();
    let sys_path = py.module("sys").unwrap().attr("path").unwrap();
    for directory in ["../../src", "../../tests"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(directory);
        sys_path
            .method(
                "insert",
                &[
                    &py.int(0).unwrap(),
                    &py.text(path.to_str().unwrap()).unwrap(),
                ],
            )
            .unwrap();
    }
    drop(sys_path);
    Some(py)
}
