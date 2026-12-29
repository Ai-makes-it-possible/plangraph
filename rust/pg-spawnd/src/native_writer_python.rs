//! Runtime library search path for the Python on the writer's admitted tool PATH.
use std::{path::Path, process::Command};

#[cfg(target_os = "linux")]
use std::{cell::RefCell, collections::HashMap, path::PathBuf, time::Duration};

#[cfg(target_os = "linux")]
thread_local! {
    static LIBRARIES: RefCell<HashMap<PathBuf, Option<PathBuf>>> = RefCell::default();
}

/// Make a shared Python library visible to embedded programs in turns and gates.
pub(super) fn apply(command: &mut Command, repository: &Path, tool_path: &str, inherit: bool) {
    #[cfg(target_os = "linux")]
    {
        const LOADER_PATH: &str = "LD_LIBRARY_PATH";
        let Ok(python) =
            crate::native_writer_tools::resolve_on_path(tool_path.as_ref(), repository, "python3")
        else {
            return;
        };
        let library = LIBRARIES.with(|libraries| {
            libraries
                .borrow_mut()
                .entry(python.clone())
                .or_insert_with(|| shared_library_dir(&python, tool_path))
                .clone()
        });
        let Some(library) = library else { return };
        let inherited = command
            .get_envs()
            .find(|(key, _)| *key == LOADER_PATH)
            .map_or_else(
                || inherit.then(|| std::env::var_os(LOADER_PATH)).flatten(),
                |(_, value)| value.map(ToOwned::to_owned),
            )
            .unwrap_or_default();
        let mut directories = std::env::split_paths(&inherited);
        if directories.any(|path| path == library) {
            return;
        }
        let paths = std::iter::once(library)
            .chain(std::env::split_paths(&inherited).filter(|path| !path.as_os_str().is_empty()));
        if let Ok(value) = std::env::join_paths(paths) {
            command.env(LOADER_PATH, value);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (command, repository, tool_path, inherit);
}

/// Ask this interpreter and require an installed shared object in its reported LIBDIR.
#[cfg(target_os = "linux")]
fn shared_library_dir(python: &Path, tool_path: &str) -> Option<PathBuf> {
    let mut probe = Command::new(python);
    probe.env("PATH", tool_path).args([
        "-I",
        "-B",
        "-c",
        r#"
import os, sysconfig
directory = sysconfig.get_config_var('LIBDIR')
if directory and sysconfig.get_config_var('Py_ENABLE_SHARED'):
    for key in ('INSTSONAME', 'LDLIBRARY'):
        library = sysconfig.get_config_var(key)
        if library and os.path.isfile(os.path.join(directory, library)):
            print(directory)
            break
"#,
    ]);
    let bytes = pg_worker_core::host_command::output(&mut probe, Duration::from_secs(3)).ok()?;
    let path = PathBuf::from(std::str::from_utf8(&bytes).ok()?.trim());
    (path.is_absolute() && path.is_dir()).then_some(path)
}
