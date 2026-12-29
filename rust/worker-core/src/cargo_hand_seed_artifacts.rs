//! Extract the reusable registry library units of one idle Cargo slot.
use super::{in_time, Budget, PROFILES};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// Copy complete profiles and count only their library units.
pub(super) fn copy_profiles(
    source: &Path,
    stage: &Path,
    registry: &Path,
    budget: &mut Budget<'_>,
) -> io::Result<[u64; PROFILES.len()]> {
    let mut sizes = [0; PROFILES.len()];
    let mut buffer = vec![0; 256 * 1024];
    for (profile, size) in PROFILES.into_iter().zip(&mut sizes) {
        let before = budget.left;
        copy_profile(
            &source.join(profile),
            &stage.join(profile),
            registry,
            budget,
            &mut buffer,
        )?;
        *size = before - budget.left;
    }
    Ok(sizes)
}

/// Iterate plain directories while reporting a failed read of an existing tree.
fn directories(path: &Path) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
    let entries = match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => Some(fs::read_dir(path)?),
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok(entries
        .into_iter()
        .flatten()
        .filter_map(|entry| match entry {
            Ok(entry) => match entry.file_type() {
                Ok(kind) => kind.is_dir().then_some(Ok(entry)),
                Err(error) => Some(Err(error)),
            },
            Err(error) => Some(Err(error)),
        }))
}

/// Select rustc units with registry dep-info, fingerprints and at least one library output.
fn copy_profile(
    source: &Path,
    stage: &Path,
    registry: &Path,
    budget: &mut Budget<'_>,
    buffer: &mut [u8],
) -> io::Result<()> {
    if !source.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Ok(());
    }
    for package in directories(&source.join("build"))? {
        in_time(budget.end)?;
        for unit in directories(&package?.path())? {
            in_time(budget.end)?;
            let unit = unit?;
            let hash = unit.file_name();
            let Some(hash) = hash.to_str() else {
                continue;
            };
            let path = unit.path();
            let fingerprint = path.join("fingerprint");
            if !fingerprint
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_dir())
                || !path
                    .join("out")
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_dir())
            {
                continue;
            }
            for entry in fs::read_dir(fingerprint)? {
                in_time(budget.end)?;
                let name = entry?.file_name();
                let Some(lib) = name.to_str().and_then(|s| s.strip_prefix("lib-")) else {
                    continue;
                };
                if lib.is_empty() || !lib.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                    continue;
                }
                let Some(files) = library_files(&path, registry, lib, hash)? else {
                    continue;
                };
                for from in files {
                    let to = stage.join(from.strip_prefix(source).unwrap());
                    copy_artifact(&from, &to, budget, buffer)?;
                }
            }
        }
    }
    Ok(())
}

/// Require the freshness records and a nonempty compiled library before selecting any files.
fn library_files(
    path: &Path,
    registry: &Path,
    lib: &str,
    hash: &str,
) -> io::Result<Option<Vec<PathBuf>>> {
    let outputs =
        ["rlib", "rmeta", "so"].map(|ext| path.join(format!("out/lib{lib}-{hash}.{ext}")));
    let mut files = Vec::new();
    for out in outputs {
        if regular_file(&out)?.is_some_and(|meta| meta.len() > 0) {
            files.push(out);
        }
    }
    if files.is_empty() {
        return Ok(None);
    }
    let dep_info = path.join(format!("out/{lib}-{hash}.d"));
    for (required, may_be_empty) in [
        (dep_info.clone(), false),
        (path.join(format!("fingerprint/lib-{lib}")), false),
        (path.join(format!("fingerprint/lib-{lib}.json")), false),
        (path.join(format!("fingerprint/dep-lib-{lib}")), false),
        (path.join("fingerprint/invoked.timestamp"), true),
    ] {
        if !regular_file(&required)?.is_some_and(|meta| may_be_empty || meta.len() > 0) {
            return Ok(None);
        }
        files.push(required);
    }
    Ok(registry_package(&dep_info, registry)?.then_some(files))
}

/// Distinguish absent or nonregular artifacts from a failed read of the donor.
fn regular_file(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(meta.is_file().then_some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Open only a plain artifact, even if a non-Cargo process changed the donor tree.
fn open_artifact(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

/// Stream file data without importing permissions. Preserve Cargo's freshness timestamp.
fn copy_artifact(
    from: &Path,
    to: &Path,
    budget: &mut Budget<'_>,
    buffer: &mut [u8],
) -> io::Result<()> {
    let mut source = open_artifact(from)?;
    let meta = source.metadata()?;
    budget.check(meta.len())?;
    fs::create_dir_all(to.parent().unwrap())?;
    let mut artifact = File::create_new(to)?;
    let mut remaining = meta.len();
    while remaining != 0 {
        in_time(budget.end)?;
        let limit = remaining.min(buffer.len() as u64) as usize;
        let size = source.read(&mut buffer[..limit])?;
        if size == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        budget.check(size as u64)?;
        artifact.write_all(&buffer[..size])?;
        remaining -= size as u64;
        budget.left -= size as u64;
    }
    in_time(budget.end)?;
    artifact.set_modified(meta.modified()?)
}

/// rustc writes the crate root first. Require an unpacked package under this Cargo home.
fn registry_package(dep_info: &Path, registry: &Path) -> io::Result<bool> {
    let mut line = String::new();
    BufReader::new(open_artifact(dep_info)?.take(64 * 1024)).read_line(&mut line)?;
    let Some((_, inputs)) = line.split_once(": ") else {
        return Ok(false);
    };
    let source = dep_path(inputs);
    let source = Path::new(&source);
    if !source.is_absolute() {
        return Ok(false);
    }
    let Ok(source) = source.canonicalize() else {
        return Ok(false);
    };
    let Ok(relative) = source.strip_prefix(registry) else {
        return Ok(false);
    };
    let package: PathBuf = relative.components().take(2).collect();
    Ok(relative != package && registry.join(package).join(".cargo-ok").is_file())
}

/// Decode the escaped whitespace in the first rustc dependency path.
fn dep_path(inputs: &str) -> String {
    let mut path = String::new();
    let mut chars = inputs.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_whitespace() {
            break;
        }
        if c == '\\' && chars.peek().is_some_and(|next| next.is_ascii_whitespace()) {
            path.push(chars.next().unwrap());
        } else {
            path.push(c);
        }
    }
    path
}
