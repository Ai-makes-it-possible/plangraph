//! Read what goes into a release, refusing links and anything that is no regular file.

use super::web_release::Files;
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

/// A refusal names the source and never its path, so that one fault keeps one message.
fn refused(label: &str) -> io::Error {
    io::Error::other(format!("{label}: source is a link or no regular file"))
}

/// The bytes of a regular file, or `None` when there is none.
pub(super) fn file(path: &Path, label: &str) -> io::Result<Option<Vec<u8>>> {
    file_with_metadata(path, label).map(|found| found.map(|(bytes, _)| bytes))
}

/// Read the source bytes and metadata from the same open file.
pub(super) fn file_with_metadata(
    path: &Path,
    label: &str,
) -> io::Result<Option<(Vec<u8>, fs::Metadata)>> {
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) if fs::symlink_metadata(path).is_ok_and(|meta| !meta.is_file()) => {
            return Err(refused(label));
        }
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(refused(label));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some((bytes, metadata)))
}

/// Add the files of a folder under `prefix`, except the named top entries. A folder that is
/// not there adds nothing.
pub(super) fn tree(
    root: &Path,
    prefix: &str,
    skipped: &[&str],
    label: &str,
    files: &mut Files,
) -> io::Result<()> {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err(refused(label)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| refused(label))?;
        if skipped.contains(&name.as_str()) {
            continue;
        }
        let key = format!("{prefix}{name}");
        if entry.file_type()?.is_dir() {
            tree(&entry.path(), &format!("{key}/"), &[], label, files)?;
        } else {
            let bytes = file(&entry.path(), label)?.ok_or_else(|| refused(label))?;
            files.insert(key, bytes);
        }
    }
    Ok(())
}

/// Keep the groups source clock when a new release rewrites the copied bytes.
pub(super) fn groups(path: &Path) -> io::Result<Option<Vec<u8>>> {
    Ok(
        file_with_metadata(path, "groups.json")?.map(|(bytes, metadata)| {
            let Ok(mut groups) =
                serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes)
            else {
                return bytes;
            };
            let stamp = metadata
                .modified()
                .ok()
                .map(|time| chrono::DateTime::<chrono::Utc>::from(time).timestamp());
            groups.insert("source_modified_at".into(), serde_json::json!(stamp));
            serde_json::Value::Object(groups).to_string().into_bytes()
        }),
    )
}
