#[path = "../../test_support/python.rs"]
mod test_python;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use test_python::cargo_paths;

/// An archived test's Python subprocess must import the relocated checkout.
#[test]
fn python_command_uses_runtime_checkout() {
    const FIXTURE_MANIFEST: &str = "PG_TEST_RELOCATED_MANIFEST";

    if let Some(manifest) = std::env::var_os(FIXTURE_MANIFEST) {
        let repo = Path::new(&manifest).join("../..");
        let command = test_python::command();
        let pythonpath = command
            .get_envs()
            .find(|(name, _)| *name == "PYTHONPATH")
            .and_then(|(_, value)| value)
            .unwrap();
        assert_eq!(
            Path::new(pythonpath).canonicalize().unwrap(),
            repo.join("src").canonicalize().unwrap()
        );
        assert_eq!(
            Path::new(command.get_program()).canonicalize().unwrap(),
            repo.join(venv_python()).canonicalize().unwrap()
        );
        assert_eq!(
            cargo_paths::cargo_path!("CARGO_BIN_EXE_live_probe_child"),
            PathBuf::from(std::env::var_os("NEXTEST_BIN_EXE_live_probe_child").unwrap())
        );
        return;
    }

    let repo = tempfile::tempdir().unwrap();
    let manifest = repo.path().join("rust/worker-core");
    fs::create_dir_all(&manifest).unwrap();
    fs::create_dir_all(repo.path().join("src/plangraph")).unwrap();
    let interpreter = repo.path().join(venv_python());
    fs::create_dir_all(interpreter.parent().unwrap()).unwrap();
    fs::write(&interpreter, "").unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "python_command_uses_runtime_checkout"])
        .env(FIXTURE_MANIFEST, &manifest)
        .env("CARGO_MANIFEST_DIR", &manifest)
        .env(
            "CARGO_BIN_EXE_live_probe_child",
            repo.path().join("cargo-bin"),
        )
        .env(
            "NEXTEST_BIN_EXE_live_probe_child",
            repo.path().join("archive-bin"),
        )
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// The helper should select the relocated virtual environment on each platform.
fn venv_python() -> &'static str {
    if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    }
}
