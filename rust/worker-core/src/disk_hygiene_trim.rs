//! Give freed space back to the disk image after a pass that freed a lot.
use crate::host_command;
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// A pass that freed more than this asks the file system to pass the space on (5 GiB).
pub const TRIM_AFTER_BYTES: u64 = 5 << 30;

const TRIM_LIMIT: Duration = Duration::from_secs(120);

/// One line per mount that was trimmed or could not be; nothing when the pass freed less than
/// [`TRIM_AFTER_BYTES`]. A failed trim never fails the pass: trimming needs rights the unit may
/// not have.
pub fn trim_mounts(
    freed_bytes: u64,
    mounts: &[PathBuf],
    mut trim: impl FnMut(&Path) -> io::Result<()>,
) -> Vec<String> {
    if freed_bytes <= TRIM_AFTER_BYTES {
        return Vec::new();
    }
    mounts
        .iter()
        .map(|mount| match trim(mount) {
            Ok(()) => format!("trimmed {}", mount.display()),
            Err(error) => format!("trim unavailable {}: {error}", mount.display()),
        })
        .collect()
}

/// Run `fstrim` on one mount point.
pub fn fstrim(mount: &Path) -> io::Result<()> {
    let output = host_command::capture(Command::new("fstrim").arg(mount), TRIM_LIMIT)?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_over_five_gib_trims_every_mount_and_names_a_failure() {
        let mounts = [PathBuf::from("/a"), PathBuf::from("/b")];
        let mut seen = Vec::new();
        let lines = trim_mounts(TRIM_AFTER_BYTES + 1, &mounts, |mount| {
            seen.push(mount.to_owned());
            if mount == Path::new("/b") {
                Err(io::Error::other("Operation not permitted"))
            } else {
                Ok(())
            }
        });
        assert_eq!(seen, mounts);
        assert_eq!(
            lines,
            ["trimmed /a", "trim unavailable /b: Operation not permitted"]
        );
    }

    #[test]
    fn a_pass_of_five_gib_or_less_trims_nothing() {
        let lines = trim_mounts(TRIM_AFTER_BYTES, &[PathBuf::from("/a")], |_| {
            panic!("no trim below the threshold")
        });
        assert!(lines.is_empty());
    }
}
