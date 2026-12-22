//! Re-run one test in its own interpreter with a database and the recording tools on `PATH`.
use super::super::super::super::daemon::test_support::{interpreter_with, keeper_postgres};
use super::super::super::Python;
use super::probes::{fake_git, FAKE_GH, FAKE_SPAWND};
use pg_worker_core::{executable_test_support::write_executable, test_process};
use std::path::PathBuf;

/// Run a test in its own interpreter with a disposable database and the recording `git`.
pub(super) fn interpreter(name: &str) -> Option<(Python, PathBuf)> {
    const SHIMS: &str = "PG_UNLOCKED_SHIMS";
    // The test names are relative to the parent `tests` module.
    let tests = module_path!().trim_end_matches("::child");
    let py = interpreter_with(tests, name, |child| {
        child.env_remove(SHIMS);
        let shims = tempfile::tempdir().unwrap();
        let postgres = keeper_postgres::command();
        if let Some(postgres) = &postgres {
            for (key, value) in postgres.get_envs() {
                match value {
                    Some(value) => child.env(key, value),
                    None => child.env_remove(key),
                };
            }
            let search = std::env::var_os("PATH").unwrap();
            let real = std::env::split_paths(&search)
                .map(|directory| directory.join("git"))
                .find(|path| test_process::executable(path))
                .expect("git on PATH");
            write_executable(shims.path().join("git"), fake_git(&real));
            write_executable(shims.path().join("gh"), FAKE_GH);
            write_executable(shims.path().join("pg-spawnd"), FAKE_SPAWND);
            // The keeper's helper is the binary built for this run, not an installed one.
            let policy = crate::test_python::cargo_binary("plangraph")
                .expect("build the checkout's plangraph binary");
            child.env("PG_KEEPER_POLICY_BIN", std::path::absolute(policy).unwrap());
            let path = std::env::join_paths(
                std::iter::once(shims.path().to_owned()).chain(std::env::split_paths(&search)),
            )
            .unwrap();
            child.env("PATH", path).env(SHIMS, shims.path());
            // The Temporal client honours a proxy; its signals stay on this machine.
            for name in ["no_proxy", "NO_PROXY"] {
                child.env(name, "127.0.0.1,localhost");
            }
        }
        (postgres, shims)
    })?;
    std::env::var_os(SHIMS).map(|shims| (py, shims.into()))
}
