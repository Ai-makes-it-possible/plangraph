#[path = "cargo_manifest.rs"]
pub(super) mod cargo_manifest;

use cargo_manifest::manifest_dir;
use std::{env, path::Path, process::Command};

pub(crate) fn checkout_source() -> std::path::PathBuf {
    manifest_dir()
        .ancestors()
        .map(|dir| dir.join("src"))
        .find(|dir| dir.join("plangraph").is_dir())
        .expect("crate must belong to a plangraph checkout")
}

/// Pick the checkout's venv or a system Python and replace inherited Python settings.
pub fn command() -> Command {
    let source = checkout_source();
    let root = source.parent().expect("source directory has a checkout");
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
        .env("PYTHONPATH", &source)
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
    command
}

/// Compile the interpreter fixture only in test binaries that depend on PyO3.
#[allow(unused_macros)]
macro_rules! embedded_python_scope {
    ($source:path $(, $key:literal = $value:expr)*) => {
        mod embedded_python {
            use pyo3::{prelude::*, types::PyList};
            use std::sync::Mutex;

            static INTERPRETER: Mutex<()> = Mutex::new(());

            struct Scope<'py, 'env> {
                sys: Bound<'py, PyModule>,
                original_path: Bound<'py, PyList>,
                env: Bound<'py, PyAny>,
                saved: Vec<(&'env str, Option<Bound<'py, PyAny>>)>,
            }

            impl Drop for Scope<'_, '_> {
                fn drop(&mut self) {
                    self.sys
                        .setattr("path", &self.original_path)
                        .expect("restore Python import path");
                    for (key, value) in self.saved.drain(..).rev() {
                        match value {
                            Some(value) => self.env.set_item(key, value),
                            None if self.env.contains(key).unwrap_or(false) => {
                                self.env.del_item(key)
                            }
                            None => Ok(()),
                        }
                        .expect("restore Python fixture environment");
                    }
                }
            }

            /// Run a test against the checkout, restoring interpreter globals on unwind.
            pub(super) fn with_source(test: impl FnOnce(Python<'_>) -> PyResult<()>) {
                let settings: &[(&str, &str)] = &[$(($key, $value)),*];
                let _guard = INTERPRETER
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                Python::attach(|py| {
                    let sys = py.import("sys").unwrap();
                    let original_path = sys.getattr("path").unwrap().cast_into::<PyList>().unwrap();
                    let path = original_path.get_slice(0, original_path.len());
                    let source = $source();
                    path.insert(0, source.to_str().expect("Python source path is UTF-8"))
                        .unwrap();
                    let mut scope = Scope {
                        env: py.import("os").unwrap().getattr("environ").unwrap(),
                        sys,
                        original_path,
                        saved: Vec::new(),
                    };
                    scope.sys.setattr("path", path).unwrap();
                    for &(key, value) in settings {
                        scope.saved.push((key, scope.env.get_item(key).ok()));
                        scope.env.set_item(key, value).unwrap();
                    }
                    if let Err(error) = test(py) {
                        error.print(py);
                        panic!("embedded Python fixture failed");
                    }
                });
            }
        }
    };
}

#[allow(unused_imports)]
pub(crate) use embedded_python_scope;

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
