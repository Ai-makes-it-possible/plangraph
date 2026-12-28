//! Same-directory replacement of regular files, with durable publication on Unix.
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

/// Require a regular file or a destination that does not exist yet.
pub fn regular(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
            Err(io::Error::other("target must be a regular file"))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Write private file contents by same-directory replacement.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_with(path, |file| file.write_all(bytes))
}

/// Stage file contents next to their destination before replacing the name.
pub fn replace_with(
    path: &Path,
    prepare: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    regular(path)?;
    stage_replacement(path, prepare)
}

/// Atomically publish a staged file after the caller validates the destination type.
pub fn stage_replacement(
    path: &Path,
    prepare: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    prepare(file.as_file_mut())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
