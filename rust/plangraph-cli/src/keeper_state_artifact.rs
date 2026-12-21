//! Install and preflight the release-matched Keeper state extension.
use crate::{
    atomic,
    deploy_manifest::stamp::{sha256_file, ReleaseStamp},
};
use pg_worker_core::host_command;
use serde::{Deserialize, Serialize};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) const CRATE_PATH: &str = "rust/pg-keeper-state/Cargo.toml";
const ABI: &str = "abi3-cpython-311";
const CACHE_NAME: &str = "keeper-state-extension";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub sha256: String,
    pub platform: String,
    pub abi: String,
    pub release_stamp: String,
}

/// Identify the Rust target's OS and architecture before attempting a dynamic load.
fn platform() -> String {
    format!("{}-{}", env::consts::OS, env::consts::ARCH)
}

impl Artifact {
    /// Attest the built extension before it leaves the Cargo target.
    pub fn from_file(file: &Path, release_stamp: &str) -> io::Result<Self> {
        atomic::regular(file)?;
        Ok(Self {
            sha256: sha256_file(file).map_err(io::Error::other)?,
            platform: platform(),
            abi: ABI.into(),
            release_stamp: release_stamp.into(),
        })
    }

    /// Compare the candidate's platform, ABI and contents before any publication.
    pub fn verify_file(&self, file: &Path) -> io::Result<()> {
        if !self.compatible() {
            return Err(io::Error::other(
                "Keeper state extension platform or ABI mismatch",
            ));
        }
        if Artifact::from_file(file, &self.release_stamp)?.sha256 != self.sha256 {
            return Err(io::Error::other("Keeper state extension digest mismatch"));
        }
        Ok(())
    }

    /// Require the same platform, stable ABI marker and a valid artifact digest.
    pub(crate) fn compatible(&self) -> bool {
        self.platform == platform()
            && self.abi == ABI
            && crate::runner::download::valid_hash(&self.sha256)
    }
}

/// Find the Cargo cdylib produced for the local platform.
pub(crate) fn build_path(artifacts: &Path) -> PathBuf {
    artifacts.join(format!(
        "{}pg_keeper_state{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    ))
}

/// Find the retained artifact on a host that can share its installed release.
pub(crate) fn cache_path(bin: &Path) -> PathBuf {
    bin.join(CACHE_NAME)
}

/// Install the extension as a sibling of the Python bridges.
pub fn package_path(repo: &Path) -> PathBuf {
    repo.join("src/plangraph/keeper").join(if cfg!(windows) {
        "_state.pyd"
    } else {
        "_state.abi3.so"
    })
}

/// Select the target checkout's interpreter, preserving a virtualenv's executable path.
pub(crate) fn interpreter(repo: &Path) -> Command {
    let venv = repo.join(if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    });
    if let Some(python) = env::var_os("PG_KEEPER_PYTHON") {
        Command::new(python)
    } else if venv.is_file() {
        Command::new(venv)
    } else {
        crate::base_fresh::python_command(Some(repo))
    }
}

const PROBE: &str = r#"
import importlib, pathlib, sys, sysconfig
root, extension = map(pathlib.Path, sys.argv[1:])
if sys.flags.isolated:
    sys.path.insert(0, str(root))
if sys.implementation.name != 'cpython' or sys.version_info < (3, 11) or sysconfig.get_config_var('Py_GIL_DISABLED'):
    raise RuntimeError('Keeper state requires a GIL-enabled CPython 3.11 or newer')
native = importlib.import_module('plangraph.keeper._state')
if pathlib.Path(native.__file__).resolve() != extension.resolve():
    raise RuntimeError('Keeper state resolved outside its candidate package')
if not all(callable(getattr(native, name)) for name in ('fold', 'assert_unlocked')):
    raise RuntimeError('Keeper state native entry point is missing')
if (type(native.EVENT_TYPES), type(native.STATE_EVENT_TYPES), type(native.INERT_EVENT_TYPES)) != (tuple, frozenset, frozenset):
    raise RuntimeError('Keeper state registry exports have unexpected types')
for module in ('keeper.events', 'keeper.store', 'planner.phase_finish'):
    loaded = importlib.import_module('plangraph.' + module)
    if not pathlib.Path(loaded.__file__).resolve().is_relative_to(root.resolve()):
        raise RuntimeError('Keeper state dependent resolved outside its candidate package')
"#;

/// Load the exact native artifact and its consumers in a fresh target interpreter.
pub(crate) fn probe(command: &mut Command, repo: &Path) -> io::Result<()> {
    probe_configured(command.arg("-I"), repo)
}

/// Check the package selected by the launch environment of an already configured Keeper unit.
fn probe_configured(command: &mut Command, repo: &Path) -> io::Result<()> {
    let result = host_command::capture(
        command
            .current_dir(repo)
            .args(["-c", PROBE])
            .arg(repo.join("src"))
            .arg(package_path(repo)),
        Duration::from_secs(20),
    )?;
    if !result.status.success() {
        return Err(io::Error::other(format!(
            "Keeper state import preflight failed: {}",
            pg_worker_core::redact::redact(String::from_utf8_lossy(&result.stderr).trim())
        )));
    }
    Ok(())
}

/// Stage a verified artifact and restore the previous package if its imports fail.
pub fn stage_and_probe(
    python: &mut Command,
    repo: &Path,
    source: &Path,
    artifact: &Artifact,
) -> io::Result<()> {
    stage(repo, source, artifact, || probe(python, repo))
}

/// Use the same package replacement and rollback for checkout and unit interpreters.
fn stage(
    repo: &Path,
    source: &Path,
    artifact: &Artifact,
    verify: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    artifact.verify_file(source)?;
    let destination = package_path(repo);
    atomic::regular(&destination)?;
    if artifact.verify_file(&destination).is_ok() {
        return verify();
    }
    let backup = tempfile::NamedTempFile::new_in(destination.parent().expect("package directory"))?;
    let previous = destination.try_exists()?;
    if previous {
        fs::copy(&destination, backup.path())?;
    }
    let stage = atomic::copy(source, &destination).and_then(|()| {
        artifact.verify_file(&destination)?;
        verify()
    });
    if let Err(error) = stage {
        let restore = if previous {
            atomic::copy(backup.path(), &destination)
        } else if destination.try_exists()? {
            fs::remove_file(destination)
        } else {
            Ok(())
        };
        return match restore {
            Ok(()) => Err(error),
            Err(restore) => Err(io::Error::other(format!(
                "{error}; Keeper state rollback failed: {restore}"
            ))),
        };
    }
    Ok(())
}

/// Stage a release-pinned package before restarting Keeper in a prepared checkout.
pub fn stage_installed(repo: &Path, unit_python: Option<&mut Command>) -> io::Result<()> {
    if crate::deploy_manifest::stamp::committed_blob(repo, "HEAD", CRATE_PATH)?.is_none() {
        return Ok(());
    }
    let release = ReleaseStamp::from_repo(repo)?;
    let dirty = crate::deploy_manifest::stamp::git(
        repo,
        &["status", "--porcelain", "--", "src/plangraph"],
    )?;
    if !dirty.is_empty() {
        return Err(io::Error::other(
            "Keeper Python package differs from the release",
        ));
    }
    let home = crate::host_sync::Env::from_process()
        .home
        .ok_or_else(|| io::Error::other("cannot resolve release home"))?;
    let state = crate::host_sync::release::state_path(&home);
    let hold = fs::File::open(state.join("release-install.lock"))?;
    hold.try_lock_shared().map_err(io::Error::other)?;
    let artifact = [true, false]
        .into_iter()
        .find_map(|keeper| {
            let stamp = crate::host_sync::release::stamp_path(&state, keeper);
            crate::deploy_manifest::stamp::ReleaseReceipt::load(&stamp, &release)
                .ok()
                .filter(|receipt| receipt.activated_head() == release.head)
                .and_then(|receipt| receipt.keeper_state)
        })
        .ok_or_else(|| {
            io::Error::other("Keeper state package has no matching host release receipt")
        })?;
    let cache = cache_path(&crate::host_sync::release::binary_dir(&home));
    if let Some(command) = unit_python {
        stage(repo, &cache, &artifact, || probe_configured(command, repo))
    } else {
        stage_and_probe(&mut interpreter(repo), repo, &cache, &artifact)
    }
}
