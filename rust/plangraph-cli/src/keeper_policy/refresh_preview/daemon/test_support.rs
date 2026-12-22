//! Run embedded Keeper tests in an isolated interpreter.
use crate::keeper_policy::refresh_preview::{shared_library, Python};
use std::path::{Path, PathBuf};

/// Run an embedded-interpreter test by its defining module and name.
pub(in crate::keeper_policy::refresh_preview) fn interpreter_for(
    module_path: &str,
    name: &str,
) -> Option<Python> {
    const CHILD: &str = "PG_KEEPER_BOOTSTRAP_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module_path.split_once("::").unwrap();
        let selector = format!("{module}::{name}");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &selector, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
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
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    py.module("sys")
        .unwrap()
        .attr("path")
        .unwrap()
        .method(
            "insert",
            &[
                &py.int(0).unwrap(),
                &py.text(sources.to_str().unwrap()).unwrap(),
            ],
        )
        .unwrap();
    Some(py)
}
