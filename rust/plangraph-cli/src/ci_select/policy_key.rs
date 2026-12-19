//! Content key for the checkout's policy executable and its workspace dependencies.
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Compute a stable cache key which also changes when the shared checker changes.
pub(super) fn target(root: &Path, shared: &Path) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    for path in [
        "rust/pg-policy",
        "rust/worker-core",
        "rust/pg-reap",
        "rust/test_support",
    ] {
        collect(&root.join(path), &mut files)?;
    }
    for path in [
        "rust/Cargo.toml",
        "rust/Cargo.lock",
        "rust-toolchain.toml",
        "rust/rust-toolchain.toml",
        ".cargo/config.toml",
        "rust/.cargo/config.toml",
    ] {
        let full = root.join(path);
        if full.is_file() {
            files.push(full);
        }
    }
    files.sort();
    let mut digest = Sha256::new();
    for path in files {
        let name = path.strip_prefix(root).map_err(|error| error.to_string())?;
        let data = fs::read(&path).map_err(|error| format!("{}: {error}", name.display()))?;
        digest.update(name.to_string_lossy().replace('\\', "/").as_bytes());
        digest.update([0]);
        digest.update(data);
        digest.update([0]);
    }
    let key = format!("{:x}", digest.finalize());
    Ok(shared.join("policy-bin").join(&key[..16]))
}

/// Inspect source directories while excluding local Cargo build products.
fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() && entry.file_name() != "target" {
            collect(&entry.path(), files)?;
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reuse binaries for equal sources and invalidate them when the reader changes.
    #[test]
    fn policy_key_tracks_shared_docs_reader() {
        let left = tempfile::tempdir().unwrap();
        let right = tempfile::tempdir().unwrap();
        let shared = tempfile::tempdir().unwrap();
        let write = |root: &Path, text: &str| {
            let dir = root.join("rust/worker-core/src");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("writer_docs_map.rs"), text).unwrap();
        };
        write(left.path(), "base");
        write(right.path(), "base");
        let original = target(left.path(), shared.path()).unwrap();
        assert_eq!(original, target(right.path(), shared.path()).unwrap());
        write(right.path(), "changed");
        assert_ne!(original, target(right.path(), shared.path()).unwrap());
    }
}
