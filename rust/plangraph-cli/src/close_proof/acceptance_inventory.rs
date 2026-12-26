//! Validate acceptance declarations against the source checkout and release inventory.
use super::{named_test, Acceptance};
use crate::deploy_manifest::Manifest;
use std::{fs, path::Path};

/// An acceptance program must be a deployed binary declared by this revision.
pub(super) fn deployed(manifest: &Manifest, program: &str) -> bool {
    manifest
        .binary
        .iter()
        .any(|binary| binary.not_deployed.is_none() && program == binary.bin)
}

/// Check every declaration in the checkout used by CI.
fn validate(root: &Path) -> Result<usize, String> {
    let root = root
        .canonicalize()
        .map_err(|_| "acceptance checkout is unavailable")?;
    let manifest = Manifest::load_from_repo(&root)?;
    let directory = root.join("acceptance.d");
    let entries = fs::read_dir(directory).map_err(|_| "acceptance.d is unavailable")?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|_| "acceptance.d entry is unreadable")?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("invalid acceptance filename")?;
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            return Err(format!("acceptance.d/{stem}.toml is not a regular file"));
        }
        let bytes = fs::read(&path).map_err(|_| format!("cannot read acceptance.d/{stem}.toml"))?;
        Acceptance::parse(stem, &bytes)
            .and_then(|plan| {
                plan.validate_sources(
                    |test| {
                        root.join(&test.file)
                            .canonicalize()
                            .ok()
                            .filter(|path| path.starts_with(&root) && path.is_file())
                            .and_then(|path| fs::read_to_string(path).ok())
                            .is_some_and(|source| named_test(test, &source))
                    },
                    |program| deployed(&manifest, program),
                )
            })
            .map_err(|error| format!("acceptance.d/{stem}.toml: {error}"))?;
        count += 1;
    }
    Ok(count)
}

/// Report declaration failures with a nonzero exit for CI.
pub(super) fn run(root: &Path) -> i32 {
    match validate(root) {
        Ok(count) => {
            println!("Checked {count} acceptance declarations.");
            0
        }
        Err(error) => {
            eprintln!("close-proof: {}", pg_worker_core::redact::redact(&error));
            1
        }
    }
}
