//! Make the selected embedded Python runtime available to the CLI's clean-environment callers.

/// Retain the linker's Python library directory on platforms that support a runtime search path.
fn main() {
    configure_batch_graph_fixture();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if !matches!(target_os.as_str(), "linux" | "macos") {
        return;
    }
    let python = pyo3_build_config::get();
    if let Some(directory) = python.lib_dir.as_deref().filter(|_| python.shared) {
        println!("cargo:rustc-link-arg-bin=plangraph=-Wl,-rpath");
        println!("cargo:rustc-link-arg-bin=plangraph=-Xlinker");
        println!("cargo:rustc-link-arg-bin=plangraph={directory}");
    }
}

/// Let ordinary Cargo runs report the database cases as ignored and fixture runs list them.
fn configure_batch_graph_fixture() {
    println!("cargo:rustc-check-cfg=cfg(keeper_batch_postgres)");
    println!("cargo:rerun-if-env-changed=FIXTURE_TARGETS");
    // The fixture archive is compiled before the CI job opens its database.
    let ci_build = std::env::var("FIXTURE_TARGETS").is_ok_and(|targets| {
        targets
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|args| args == ["--test", "keeper_storage_schema"])
    });
    if ci_build {
        println!("cargo:rustc-cfg=keeper_batch_postgres");
    }
}
