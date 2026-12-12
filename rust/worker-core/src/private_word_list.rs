//! Locate the host vocabulary shared by public-output checks.
use std::path::{Path, PathBuf};

/// Resolve the configured list path, even when the file is absent.
pub fn path(home: &Path) -> PathBuf {
    explicit().unwrap_or_else(|| default_path(home))
}

/// Pass an explicit path through to the scrubber so it can report an unreadable list.
pub fn configured() -> Option<PathBuf> {
    explicit().or_else(|| {
        let path = default_path(&std::env::home_dir()?);
        match path.metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            _ => Some(path),
        }
    })
}

/// The vocabulary path shared with the pre-push hook.
fn default_path(home: &Path) -> PathBuf {
    home.join(".config/plangraph/scrub-words.txt")
}

/// The optional override supplied by the host.
fn explicit() -> Option<PathBuf> {
    std::env::var_os("PLANGRAPH_SCRUB_WORDS")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}
