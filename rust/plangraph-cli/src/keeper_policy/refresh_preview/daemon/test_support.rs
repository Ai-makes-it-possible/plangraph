//! Run embedded Keeper tests in an isolated interpreter.
use crate::keeper_policy::refresh_preview::{shared_library, Python};
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Start the daemon through its production entry with `run` replaced, which leaves bound what
/// must hold before the HTTP thread takes a connection.
pub(in crate::keeper_policy::refresh_preview) fn start_daemon_without_serving(py: &Python) {
    start_daemon_with_rules_without_serving(py, &serde_json::json!({}));
}

/// Bind production callbacks using a fixture Keeper configuration.
pub(in crate::keeper_policy::refresh_preview) fn start_daemon_with_rules_without_serving(
    py: &Python,
    rules: &serde_json::Value,
) {
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let served = [("return_value", &py.int(0).unwrap())];
    let daemon = py.module("plangraph.keeper.daemon").unwrap();
    daemon
        .set("run", &mock.call(&[], &served).unwrap())
        .unwrap();
    let types = py.module("types").unwrap();
    let config = types.method("SimpleNamespace", &[]).unwrap();
    config.set("_data", &py.json(rules).unwrap()).unwrap();
    assert_eq!(py.run_daemon(&config, &py.dict().unwrap()), Ok(0));
}
