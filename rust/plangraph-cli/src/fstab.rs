//! `/etc/fstab`: every change of it by this program goes through one lock and one publish.
use crate::atomic;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// One row: what is mounted and where, with the mount point cleaned.
pub struct Row {
    pub source: String,
    pub target: PathBuf,
}

/// A mount point without doubled or trailing separators.
pub fn clean(target: &str) -> PathBuf {
    Path::new(target).components().collect()
}

pub fn rows(table: &str) -> Vec<Row> {
    table
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let source = fields.next()?.to_string();
            let target = clean(fields.next()?);
            Some(Row { source, target })
        })
        .collect()
}

/// The table's text; only an absent file reads as empty.
pub fn read(path: &Path) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        read => read,
    }
}

/// Append `line` unless the table already has what it would add; true when appended.
/// Owner and mode stay, the previous text is kept as a backup, and a table that changes
/// between the read and the rename is read again.
pub fn append(path: &Path, line: &str, present: impl Fn(&str) -> bool) -> io::Result<bool> {
    let _lock = atomic::lock(path)?;
    for _ in 0..5 {
        let before = read(path)?;
        if present(&before) {
            return Ok(false);
        }
        if !before.is_empty() {
            atomic::backup(path, before.as_bytes())?;
        }
        let gap = if before.is_empty() || before.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        match replace(path, &before, &format!("{before}{gap}{line}\n")) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            done => return done.map(|()| true),
        }
    }
    Err(io::Error::other("the mount table keeps changing"))
}

fn replace(path: &Path, before: &str, text: &str) -> io::Result<()> {
    atomic::regular(path)?;
    let old = match std::fs::metadata(path) {
        Ok(metadata) => Some(metadata),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    atomic::stage_replacement(path, |file| {
        file.write_all(text.as_bytes())?;
        keep(file, old.as_ref())?;
        if read(path)? != before {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    })
}

/// Give the replacement the owner and mode of the table it replaces.
#[cfg(unix)]
fn keep(file: &std::fs::File, old: Option<&std::fs::Metadata>) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let Some(old) = old else {
        return file.set_permissions(std::fs::Permissions::from_mode(0o644));
    };
    std::os::unix::fs::fchown(file, Some(old.uid()), Some(old.gid()))?;
    file.set_permissions(old.permissions())
}

#[cfg(not(unix))]
fn keep(file: &std::fs::File, old: Option<&std::fs::Metadata>) -> io::Result<()> {
    old.map_or(Ok(()), |old| file.set_permissions(old.permissions()))
}

/// Append `line` unless an identical line is already there.
pub fn ensure_line(path: &Path, line: &str) -> Result<(), String> {
    append(path, line, |table| table.lines().any(|l| l.trim() == line))
        .map(drop)
        .map_err(|e| format!("write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_that_changes_before_the_rename_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("fstab");
        std::fs::write(&table, "a /a x\n").unwrap();
        let first = std::cell::Cell::new(true);
        let other = |_: &str| {
            if first.replace(false) {
                std::fs::write(&table, "a /a x\nb /b x\n").unwrap();
            }
            false
        };
        // The first pass reads before the other writer's row appears.
        let appended = append(&table, "c /c x", other);
        assert!(appended.unwrap());
        assert_eq!(read(&table).unwrap(), "a /a x\nb /b x\nc /c x\n");
    }

    #[test]
    fn a_held_lock_stops_every_writer() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("fstab");
        std::fs::write(&table, "a /a x\n").unwrap();
        let _held = atomic::lock(&table).unwrap();
        assert!(ensure_line(&table, "c /c x").is_err());
        assert_eq!(read(&table).unwrap(), "a /a x\n");
    }

    #[test]
    fn mount_points_are_compared_cleaned() {
        let found = rows("# x /c\ns /mnt//work/ ext4\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target, clean("/mnt/work"));
        assert_eq!(found[0].source, "s");
    }
}
