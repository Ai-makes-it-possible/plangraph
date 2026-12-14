use std::{env, path::PathBuf};

/// Prefer the archived executable; Cargo tests can still use the compiled path.
pub(super) fn plangraph_binary() -> PathBuf {
    env::var_os("NEXTEST_BIN_EXE_plangraph")
        .or_else(|| env::var_os("CARGO_BIN_EXE_plangraph"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_plangraph")))
}
