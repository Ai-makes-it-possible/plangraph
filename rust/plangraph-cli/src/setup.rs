use crate::atomic;
use serde::Deserialize;
use std::{
    io::Write,
    path::{Component, Path, PathBuf},
    process::Command,
};

#[path = "setup_oversight.rs"]
mod oversight;
#[path = "setup_render.rs"]
mod render;

#[path = "setup_artifact.rs"]
mod artifact;
#[cfg(target_os = "linux")]
#[path = "setup_compiler_cache.rs"]
mod compiler_cache;
#[path = "setup_components.rs"]
mod components;
#[cfg(target_os = "linux")]
#[path = "setup_fleet.rs"]
mod fleet;
#[path = "setup_opencode.rs"]
mod opencode;
#[cfg(target_os = "linux")]
#[path = "setup_work_places.rs"]
mod work_places;
pub(crate) mod wsl_interop;

pub const MANIFEST: &str = include_str!("../../../setup/manifest.toml");
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub files: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub architectures: Vec<String>,
    #[serde(default)]
    pub explicit: bool,
    pub component: String,
    pub target: String,
    pub format: String,
    #[serde(default)]
    pub content: String,
    pub artifact: Option<artifact::Spec>,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Apply,
    Check,
    DryRun,
}

/// Install or inspect a supplied file manifest during bootstrap.
pub fn run(home: &Path, manifest: &str, mode: Mode) -> (i32, Vec<String>) {
    run_files(home, manifest, mode, None)
}

/// Dispatch fleet setup after validating identity, or run an explicit bootstrap or tool installer.
pub fn run_selected(
    home: &Path,
    manifest: &str,
    mode: Mode,
    component: Option<&str>,
) -> (i32, Vec<String>) {
    run_selected_with_env(
        home,
        manifest,
        mode,
        component,
        &crate::env::process_unicode(),
    )
}

/// Dispatch setup using the same merged settings as the CLI's other commands.
pub fn run_selected_with_env(
    home: &Path,
    manifest: &str,
    mode: Mode,
    component: Option<&str>,
    #[cfg_attr(not(unix), allow(unused_variables))] env: &std::collections::BTreeMap<
        String,
        String,
    >,
) -> (i32, Vec<String>) {
    #[cfg(unix)]
    if mode == Mode::Check && component == Some(crate::owner_web::COMPONENT) {
        return crate::owner_web::check_notices(home, env);
    }
    #[cfg(target_os = "linux")]
    if component == Some(work_places::COMPONENT) {
        return work_places::run(home, mode);
    }
    if component == Some(wsl_interop::COMPONENT) {
        return wsl_interop::run(mode, true);
    }
    if component == Some(oversight::COMPONENT) && cfg!(target_os = "linux") {
        return oversight::run(home, mode);
    }
    if component == Some(render::COMPONENT) && cfg!(target_os = "linux") {
        return render::run(home, mode);
    }
    if component == Some(opencode::COMPONENT) {
        return opencode::run(home, mode);
    }
    if component == Some("ci-dependencies") {
        return ci_dependencies(mode);
    }
    if component == Some("bootstrap-files") {
        return run(home, manifest, mode);
    }
    if matches!(component, Some("rust-build" | "sccache" | "sccache-client")) {
        return run_files(home, manifest, mode, component);
    }
    #[cfg(target_os = "linux")]
    let places = if component.is_none() {
        match work_places::prepare(home, mode, false) {
            Ok(places) => places,
            Err(report) => return report,
        }
    } else {
        None
    };
    let fleet = match components::run(home, mode, component) {
        Ok(report) => report,
        Err(reason) => return (2, vec![reason.into()]),
    };
    if component.is_some() {
        return fleet.unwrap_or_else(|| run_files(home, manifest, mode, component));
    }
    // The running host-sync may read the next release's deployment inventory.
    // Keep the local kernel check with the setup binary so the inventory schema stays compatible.
    let mut fleet = fleet.unwrap_or_default();
    wsl_interop::append(mode, &mut fleet);
    let (fleet_code, mut rows) = fleet;
    let (file_code, file_rows) = run_files(home, manifest, mode, component);
    rows.extend(file_rows);
    // After the files: the environment file it adds to is one of them.
    let (path_code, path_rows) = opencode::run(home, mode);
    rows.extend(path_rows);
    let code = fleet_code.max(file_code).max(path_code);
    #[cfg(target_os = "linux")]
    let code = {
        let (code_places, places_rows) = if mode == Mode::Apply {
            work_places::run_general(home, mode)
        } else {
            work_places::finish(home, mode, places)
        };
        rows.extend(places_rows);
        code.max(code_places)
    };
    (code, rows)
}

/// Apply the file-component manifest without depending on a fleet registry.
fn run_files(
    home: &Path,
    manifest: &str,
    mode: Mode,
    component: Option<&str>,
) -> (i32, Vec<String>) {
    let manifest: Manifest = match toml::from_str(manifest) {
        Ok(m) => m,
        Err(_) => return (2, vec!["setup manifest refused invalid manifest".into()]),
    };
    let mut rows = Vec::new();
    let mut changed = 0;
    let mut failed = 0;
    for entry in manifest.files {
        if component.map_or(entry.explicit, |name| name != entry.component) {
            continue;
        }
        if !entry.platforms.is_empty()
            && !entry.platforms.iter().any(|os| os == std::env::consts::OS)
        {
            continue;
        }
        if !entry.architectures.is_empty()
            && !entry
                .architectures
                .iter()
                .any(|arch| arch == std::env::consts::ARCH)
        {
            continue;
        }
        let target = Path::new(&entry.target);
        let safe = !entry.target.is_empty()
            && target
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        if !safe {
            rows.push(format!("{} target refused unsafe path", entry.component));
            failed += 1;
            continue;
        }
        let path = home.join(target);
        // A satisfied file needs no lock acquisition, which would update the lock's metadata.
        let result = if mode == Mode::Apply
            && !entry.explicit
            && apply(home, &path, &entry, Mode::Check).is_ok_and(|status| status == "skipped")
        {
            Ok("skipped")
        } else {
            apply(home, &path, &entry, mode)
        };
        match result {
            Ok(status) => {
                if status != "skipped" {
                    changed += 1;
                }
                rows.push(format!(
                    "{} {} {} manifest",
                    entry.component, entry.target, status
                ));
            }
            Err(error) => {
                failed += 1;
                let reason = if entry.format == "sccache-client" {
                    error.as_str()
                } else {
                    "invalid target or write failure"
                };
                rows.push(format!(
                    "{} {} refused {reason}",
                    entry.component, entry.target,
                ));
            }
        }
    }
    if component.is_some() && rows.is_empty() {
        return (
            2,
            vec!["setup component unavailable on this platform".into()],
        );
    }
    let code = if failed > 0 {
        if changed > 0 {
            3
        } else {
            2
        }
    } else if mode == Mode::Check && changed > 0 {
        1
    } else {
        0
    };
    (code, rows)
}

/// Install the embedded CI dependency lock into the caller's active virtual environment.
fn ci_dependencies(mode: Mode) -> (i32, Vec<String>) {
    const LOCK: &[u8] = include_bytes!("../../../requirements-ci.txt");
    let Some(venv) = std::env::var_os("VIRTUAL_ENV").filter(|value| !value.is_empty()) else {
        return (
            2,
            vec!["ci-dependencies requires an active virtual environment".into()],
        );
    };
    let venv = PathBuf::from(venv);
    let python = if cfg!(windows) {
        venv.join("Scripts/python.exe")
    } else {
        venv.join("bin/python")
    };
    if !venv.join("pyvenv.cfg").is_file() || !python.is_file() {
        return (
            2,
            vec!["ci-dependencies virtual environment is unavailable".into()],
        );
    }
    if mode == Mode::DryRun {
        return (
            0,
            vec!["ci-dependencies would install requirements-ci.txt".into()],
        );
    }
    let result = (|| {
        let mut lock = tempfile::NamedTempFile::new()?;
        lock.write_all(LOCK)?;
        let mut command = Command::new(python);
        command.args([
            "-I",
            "-m",
            "pip",
            "--isolated",
            "install",
            "--require-hashes",
            "--only-binary=:all:",
        ]);
        if mode == Mode::Check {
            command.args(["--dry-run", "--no-index"]);
        }
        command.arg("-r").arg(lock.path()).status()
    })();
    match result {
        Ok(status) if status.success() => (0, vec!["ci-dependencies lock satisfied".into()]),
        Ok(status) => (
            if mode == Mode::Check { 1 } else { 2 },
            vec![format!("ci-dependencies pip exited with {status}")],
        ),
        Err(error) => (2, vec![format!("ci-dependencies setup failed: {error}")]),
    }
}

/// Use the writer's target checks for both inspection and publication.
fn check_target(home: &Path, path: &Path) -> Result<(), String> {
    // Reject symlinks from the target through home; ancestors above home may be links.
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(meta) if ancestor != path && !meta.is_dir() => {
                return Err("invalid target ancestor".into());
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err("invalid target ancestor".into());
            }
            _ => {}
        }
        if ancestor == home {
            break;
        }
    }
    atomic::regular(path).map_err(|_| "target".into())
}

/// Apply a manifest entry while preserving existing operator values.
fn apply(home: &Path, path: &Path, entry: &Entry, mode: Mode) -> Result<&'static str, String> {
    apply_checked(home, path, entry, mode, |_| Ok(()))
}

/// Read and optionally check the existing assignments while holding the Apply lock.
fn apply_checked(
    home: &Path,
    path: &Path,
    entry: &Entry,
    mode: Mode,
    check_env: impl FnOnce(&std::collections::BTreeMap<String, String>) -> Result<(), String>,
) -> Result<&'static str, String> {
    check_target(home, path)?;
    let lock = if mode == Mode::Apply {
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|_| "mkdir")?;
        Some(atomic::lock(path).map_err(|_| "lock")?)
    } else {
        None
    };
    if lock.is_some() {
        check_target(home, path)?;
    }
    let snapshot = || match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    };
    let old = snapshot().map_err(|_| "read")?;
    let bytes = match entry.format.as_str() {
        "tar-executable" => {
            return artifact::install(
                path,
                old.as_deref(),
                entry.artifact.as_ref().ok_or("missing artifact")?,
                mode,
            );
        }
        "env" => {
            let text =
                std::str::from_utf8(old.as_deref().unwrap_or_default()).map_err(|_| "UTF8")?;
            let values = crate::env::parse(text)?;
            check_env(&values)?;
            let mut result = text.to_string();
            for (key, value) in crate::env::parse(&entry.content)? {
                if !values.contains_key(&key) {
                    if !result.is_empty() && !result.ends_with('\n') {
                        result.push('\n');
                    }
                    result.push_str(&format!("{key}={value}\n"));
                }
            }
            result.into_bytes()
        }
        "text" => entry.content.as_bytes().to_vec(),
        #[cfg(target_os = "linux")]
        "sccache-client" => {
            if path.with_file_name("config").symlink_metadata().is_ok() {
                return Err("Cargo uses the existing legacy .cargo/config instead".into());
            }
            compiler_cache::config(home, old.as_deref())?
        }
        _ => return Err("unknown format".into()),
    };
    if old.as_deref() == Some(bytes.as_slice()) {
        return Ok("skipped");
    }
    let status = if old.is_some() {
        "updated"
    } else {
        "installed"
    };
    match mode {
        Mode::Check => return Ok("drift"),
        Mode::DryRun => return Ok(status),
        Mode::Apply => {}
    }
    if let Some(old) = &old {
        atomic::backup(path, old).map_err(|_| "backup")?;
    }
    let mut reason = "write";
    atomic::write_checked(path, &bytes, || {
        reason = "settings-changed";
        check_target(home, path).map_err(std::io::Error::other)?;
        if snapshot()? != old {
            return Err(std::io::Error::other(reason));
        }
        reason = "write";
        Ok(())
    })
    .map_err(|_| reason)?;
    Ok(status)
}
