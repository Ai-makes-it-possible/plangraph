//! The controller programs of a release: receipted, installed, and the ones a probe runs.
use super::{executable, ReleaseReceipt};
use crate::host_sync::resolve_on_path;
use std::{env, fs, io, path::Path};

/// Every rollout host must hold these from the release it activates.
const PROGRAMS: [&str; 2] = ["plangraph", "pg-spawnd"];

/// The installed path and digest of each controller program, after `verify_installed` compared
/// the bytes with the receipt. A receipt without one is no evidence.
pub(super) fn evidence(bin: &Path, receipt: &ReleaseReceipt) -> io::Result<serde_json::Value> {
    let mut found = serde_json::Map::new();
    for program in PROGRAMS {
        let name = executable(program);
        let artifact = receipt.binaries.get(&name).ok_or_else(|| {
            io::Error::other(format!(
                "release receipt lacks the controller program {name}"
            ))
        })?;
        found.insert(
            program.into(),
            serde_json::json!({
                "path": bin.join(&name).to_string_lossy(),
                "sha256": artifact.sha256,
            }),
        );
    }
    Ok(found.into())
}

/// A probe that names a controller program runs the verified installed one, and only when its
/// own search path reaches that same file.
pub(super) fn pinned(repo: &Path, bin: &Path, argv: &[String]) -> Result<Vec<String>, String> {
    let program = Path::new(&argv[0]);
    let file = program.file_name().and_then(|file| file.to_str());
    let Some(name) = PROGRAMS
        .into_iter()
        .find(|name| file == Some(name) || file == Some(executable(name).as_str()))
    else {
        return Ok(argv.to_vec());
    };
    let installed = bin.join(executable(name));
    let found = if program.components().count() > 1 {
        Some(repo.join(program))
    } else {
        resolve_on_path(&executable(name), env::var_os("PATH").as_deref())
    }
    .ok_or_else(|| format!("{name} is not on the probe path"))?;
    let real = |path: &Path| {
        fs::canonicalize(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    if real(&found)? != real(&installed)? {
        return Err(format!(
            "the probe path runs {}, not the verified {}",
            found.display(),
            installed.display()
        ));
    }
    let mut pinned = argv.to_vec();
    pinned[0] = installed.display().to_string();
    Ok(pinned)
}
