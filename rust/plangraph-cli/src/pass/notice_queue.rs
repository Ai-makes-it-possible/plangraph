//! Private owner notice queues and append-once delivery.
use super::{
    can_open, can_update, one_line, open, whole_lines, write_line, Folder, SeenVersion, LOCK_WAIT,
};
use crate::atomic;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

impl Folder {
    /// Check the files used for normal and urgent notices without creating or locking any.
    pub(crate) fn can_append(&self, role: &str) -> bool {
        ["events", "urgent"].into_iter().all(|kind| {
            can_update(
                &self.file(role, kind),
                OpenOptions::new().read(true).append(true),
                open_notice,
            )
        }) && can_open(
            OpenOptions::new().read(true),
            &self.file(role, "urgent.taken"),
            open_notice,
        )
    }

    /// Check the notice itself before accepting a count from an events file.
    pub(crate) fn has_seen_notice(
        &self,
        role: &str,
        number: usize,
        rest: &str,
        seen_before: Option<SeenVersion>,
    ) -> io::Result<bool> {
        let Some((seen, version)) = self.seen_mark(role) else {
            return Ok(false);
        };
        if Some(version) == seen_before || seen < number {
            return Ok(false);
        }
        let events = notice_lines(&self.file(role, "events"))?;
        Ok(seen <= events.len()
            && number
                .checked_sub(1)
                .and_then(|index| events.get(index))
                .and_then(|line| line.split_once(' '))
                .is_some_and(|(_, message)| message == rest))
    }

    /// Locate an existing notice for a retry or a folder handoff.
    pub(crate) fn notice_line(&self, role: &str, rest: &str) -> io::Result<Option<usize>> {
        Ok(find(
            &notice_lines(&self.file(role, "events"))?,
            &one_line(rest),
        ))
    }

    /// Append `AT REST` to the urgent file, unless the role has it or has seen events line
    /// `number`.
    pub fn urgent_once(&self, role: &str, number: usize, at: &str, rest: &str) -> io::Result<()> {
        self.urgent_notice(role, number, at, rest, None)
    }

    /// A fallback receipt must supersede the mark captured before the append.
    pub(crate) fn urgent_notice(
        &self,
        role: &str,
        number: usize,
        at: &str,
        rest: &str,
        seen_before: Option<SeenVersion>,
    ) -> io::Result<()> {
        let path = self.file(role, "urgent");
        let _lock = atomic::lock_for(&path, LOCK_WAIT)?;
        let rest = one_line(rest);
        // In this order: a wait stores its mark before it removes what it took.
        if find(&notice_lines(&path)?, &rest).is_some()
            || find(&notice_lines(&self.file(role, "urgent.taken"))?, &rest).is_some()
            || self.has_seen_notice(role, number, &rest, seen_before)?
        {
            return Ok(());
        }
        let mut file = open_notice(
            OpenOptions::new().read(true).append(true).create(true),
            &path,
        )?;
        verify_notice_destination(&file, &path)?;
        write_line(&mut file, &format!("{at} {rest}"))
    }
}

/// Validate the descriptor itself, including links that could expose a notice elsewhere.
fn open_notice(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let file = open(options, path)?;
    notice_metadata(&file)?;
    Ok(file)
}

fn notice_metadata(file: &File) -> io::Result<fs::Metadata> {
    let metadata = file.metadata()?;
    // SAFETY: geteuid is a read-only identity query.
    if metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "notice file must be private and owned by the service user",
        ));
    }
    Ok(metadata)
}

/// A replaced queue must be checked again on a later attempt.
fn verify_notice_destination(file: &File, path: &Path) -> io::Result<()> {
    let opened = notice_metadata(file)?;
    let named = fs::symlink_metadata(path)?;
    if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
        return Err(io::Error::other("notice file changed"));
    }
    Ok(())
}

fn notice_lines(path: &Path) -> io::Result<Vec<String>> {
    match open_notice(OpenOptions::new().read(true), path) {
        Ok(mut file) => {
            let lines = read_notice_lines(&mut file)?;
            verify_notice_destination(&file, path)?;
            Ok(lines)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn read_notice_lines(file: &mut File) -> io::Result<Vec<String>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(whole_lines(&bytes))
}

/// Append `AT REST` unless a line says `REST` already; the number of that line, from 1.
pub fn append_once(path: &Path, at: &str, rest: &str) -> io::Result<usize> {
    append_checked(path, at, rest, false, || Ok(()))
}

/// Append confidential content using the same validated descriptor for deduplication and writing.
pub(crate) fn append_notice(
    path: &Path,
    at: &str,
    rest: &str,
    before_append: impl FnOnce() -> io::Result<()>,
) -> io::Result<usize> {
    append_checked(path, at, rest, true, before_append)
}

fn append_checked(
    path: &Path,
    at: &str,
    rest: &str,
    private: bool,
    before_append: impl FnOnce() -> io::Result<()>,
) -> io::Result<usize> {
    let _lock = atomic::lock_for(path, LOCK_WAIT)?;
    let rest = one_line(rest);
    let options = &mut OpenOptions::new();
    options.read(true).append(true);
    let open_target = if private { open_notice } else { open };
    let mut file = match open_target(options, path) {
        Ok(mut file) => {
            if let Some(number) = find(&read_notice_lines(&mut file)?, &rest) {
                if private {
                    verify_notice_destination(&file, path)?;
                }
                return Ok(number);
            }
            before_append()?;
            file
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            before_append()?;
            open_target(options.create_new(true), path)?
        }
        Err(error) => return Err(error),
    };
    if private {
        verify_notice_destination(&file, path)?;
    }
    write_line(&mut file, &format!("{at} {rest}"))?;
    find(&read_notice_lines(&mut file)?, &rest)
        .ok_or_else(|| io::Error::other("the appended line is gone"))
}

/// The number of the last line that says `rest` after its time.
fn find(lines: &[String], rest: &str) -> Option<usize> {
    let said = |line: &String| line.split_once(' ').is_some_and(|(_, said)| said == rest);
    lines.iter().rposition(said).map(|place| place + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pass::folder::read;

    #[test]
    fn notice_append_refuses_a_queue_replaced_after_opening() {
        let dir = tempfile::tempdir().unwrap();
        let queue = dir.path().join("writer.events");
        let original = dir.path().join("original.events");
        open_notice(OpenOptions::new().write(true).create_new(true), &queue).unwrap();
        let append = append_notice(&queue, "00:00", "fixture notice", || {
            fs::rename(&queue, &original)?;
            open_notice(OpenOptions::new().write(true).create_new(true), &queue)?;
            Ok(())
        });
        assert_eq!(append.unwrap_err().to_string(), "notice file changed");
        assert!(read(&queue).unwrap().is_empty());
        assert!(read(&original).unwrap().is_empty());
    }
}
