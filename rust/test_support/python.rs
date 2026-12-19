#[path = "cargo_manifest.rs"]
pub(super) mod cargo_manifest;

use cargo_manifest::manifest_dir;
use std::{env, path::Path, process::Command};

/// Pick the checkout's venv or a system Python and replace inherited Python settings.
pub fn command() -> Command {
    let manifest = manifest_dir();
    let root = manifest
        .ancestors()
        .find(|dir| dir.join("src/plangraph").is_dir())
        .expect("crate must belong to a plangraph checkout");
    let (bin, venv_python, system_python) = if cfg!(windows) {
        ("Scripts", "python.exe", "python.exe")
    } else {
        ("bin", "python", "python3")
    };
    let inherited_bin = env::var_os("VIRTUAL_ENV").map(|dir| Path::new(&dir).join(bin));
    let inherited_path = env::var_os("PATH").unwrap_or_default();
    let mut path: Vec<_> = env::split_paths(&inherited_path)
        .filter(|entry| {
            entry.is_absolute()
                && Some(entry) != inherited_bin.as_ref()
                && !entry
                    .parent()
                    .is_some_and(|parent| parent.join("pyvenv.cfg").is_file())
        })
        .collect();
    let venv = root.join(".venv");
    let local_python = venv.join(bin).join(venv_python);
    let use_venv = local_python.is_file();
    let executable = if use_venv {
        path.insert(0, venv.join(bin));
        local_python
    } else {
        path.iter()
            .map(|dir| dir.join(system_python))
            .find(|file| file.is_file())
            .expect("Python is required for this test")
    };
    let mut command = Command::new(executable);
    command
        .env(
            "PATH",
            env::join_paths(path).expect("valid executable search path"),
        )
        .env("PYTHONPATH", root.join("src"))
        .env_remove("VIRTUAL_ENV")
        .env_remove("PYTHONHOME")
        // A placed spawner run exports its host identity; a test's registry names other hosts.
        .env_remove("PLANGRAPH_HOST")
        .env_remove("PLANGRAPH_HOST_NAME")
        .env_remove("PLANGRAPH_PLACED_HOST")
        .env_remove("PLANGRAPH_PLACEMENT_REASON");
    if use_venv {
        command.env("VIRTUAL_ENV", venv);
    }
    let library = format!(
        "{}pg_spawnd{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    );
    if let Some(library) = env::current_exe().ok().and_then(|test_exe| {
        test_exe
            .ancestors()
            .skip(1)
            .map(|dir| dir.join(&library))
            .find(|path| path.is_file())
    }) {
        command.env("PLANGRAPH_ROUTING_LIB", library);
    }
    command
}

/// Find a CLI in the active test archive or Cargo build directory.
#[allow(dead_code)] // Only tests that invoke a Rust CLI from Python need this.
pub fn cargo_binary(name: &str) -> Option<std::path::PathBuf> {
    let test_exe = env::current_exe().expect("locate the test executable");
    let filename = format!("{name}{}", env::consts::EXE_SUFFIX);
    let staged = env::var_os(format!("NEXTEST_BIN_EXE_{name}")).map(std::path::PathBuf::from);
    staged.filter(|path| path.is_file()).or_else(|| {
        test_exe
            .ancestors()
            .skip(1)
            .map(|directory| directory.join(&filename))
            .find(|path| path.is_file() && path != &test_exe)
    })
}

/// Supply the matching dispatcher even when only the plangraph-cli package was built.
#[allow(dead_code)]
pub fn spawnd_binary() -> std::path::PathBuf {
    static DISPATCHER: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DISPATCHER
        .get_or_init(|| {
            if cargo_binary("pg-spawnd").is_none() {
                let manifest = manifest_dir();
                let workspace = manifest
                    .ancestors()
                    .find(|dir| dir.join("pg-spawnd/Cargo.toml").is_file())
                    .expect("locate the Rust workspace");
                let status = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                    .args([
                        "build",
                        "--locked",
                        "-p",
                        "pg-spawnd",
                        "--lib",
                        "--bin",
                        "pg-spawnd",
                    ])
                    .current_dir(workspace)
                    .status()
                    .expect("build the candidate pg-spawnd");
                assert!(status.success(), "pg-spawnd fixture build failed: {status}");
            }
            cargo_binary("pg-spawnd").expect("locate the candidate pg-spawnd")
        })
        .clone()
}

/// Put the CLI built for this test run ahead of installed copies in the Python subprocess.
#[allow(dead_code)] // Only tests whose Python subprocess looks up a CLI on PATH need this.
pub fn use_cargo_binary(command: &mut Command, name: &str) -> bool {
    // Absolute, because the Python subprocess may run from another directory.
    let Some(binary) = cargo_binary(name).and_then(|path| std::path::absolute(path).ok()) else {
        return false;
    };
    if name == "plangraph" {
        command.env("PG_KEEPER_POLICY_BIN", &binary);
    }
    let path = command
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .expect("the Python test command sets PATH");
    let path = env::join_paths(
        std::iter::once(
            binary
                .parent()
                .expect("the CLI has a parent directory")
                .to_path_buf(),
        )
        .chain(env::split_paths(path)),
    )
    .expect("valid executable search path");
    command.env("PATH", path);
    true
}
