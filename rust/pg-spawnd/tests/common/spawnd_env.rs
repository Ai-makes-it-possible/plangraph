//! Let a cleared-environment Python child find the pg-spawnd under test.
use crate::cargo_paths;
use std::{path::PathBuf, process::Command};

/// Resolve the checkout that contains the running test's crate.
pub fn checkout() -> PathBuf {
    cargo_paths::cargo_path!("CARGO_MANIFEST_DIR").join("../..")
}

/// Production resolves the installed pg-spawnd beside pg-jail; `build_target_binary`
/// honours the same pairing when `CARGO_MANIFEST_DIR` and `PG_JAIL_BIN` are set.
pub fn expose_spawnd(command: &mut Command) -> &mut Command {
    let spawnd = cargo_paths::cargo_path!("CARGO_BIN_EXE_pg-spawnd");
    command
        .env(
            "CARGO_MANIFEST_DIR",
            cargo_paths::cargo_path!("CARGO_MANIFEST_DIR"),
        )
        .env("PG_JAIL_BIN", spawnd.with_file_name("pg-jail"))
}
