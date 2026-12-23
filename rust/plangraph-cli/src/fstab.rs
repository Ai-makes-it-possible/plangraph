//! `/etc/fstab`: every change of it by this program goes through one lock and one publish.
use crate::atomic;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

/// One row: what is mounted, where (cleaned) and with which options.
pub struct Row {
    pub source: String,
    pub target: PathBuf,
    pub options: String,
}

/// A mount point without doubled or trailing separators.
pub fn clean(target: &str) -> PathBuf {
    Path::new(target).components().collect()
}

/// The fields of a row and where each starts. fstab(5) separates them with space and tab
/// only; any other blank belongs to its field.
fn fields(line: &str) -> Vec<(usize, &str)> {
    let body = line.trim_end_matches(['\n', '\r']);
    if body.trim_start_matches([' ', '\t']).starts_with('#') {
        return Vec::new();
    }
    let mut start = 0;
    let mut found = Vec::new();
    for field in body.split([' ', '\t']) {
        if !field.is_empty() {
            found.push((start, field));
        }
        start += field.len() + 1;
    }
    found
}

fn row(fields: &[(usize, &str)]) -> Option<Row> {
    let [(_, source), (_, target), rest @ ..] = fields else {
        return None;
    };
    Some(Row {
        source: source.to_string(),
        target: clean(target),
        options: rest.get(1).map_or_else(String::new, |f| f.1.to_string()),
    })
}

/// Every row. One whose mount point steps back with `..` cannot be compared and is refused.
pub fn rows(table: &str) -> Result<Vec<Row>, String> {
    table
        .split('\n')
        .enumerate()
        .filter_map(|(number, line)| Some((number + 1, row(&fields(line))?)))
        .map(|(number, row)| {
            if row.target.components().any(|c| c == Component::ParentDir) {
                return Err(format!(
                    "/etc/fstab row {number}: a mount point with `..` cannot be judged"
                ));
            }
            Ok(row)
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

/// Change the table under the lock; `change` gives the new text, or `None` to leave it.
/// Owner and mode stay, the previous text is kept as a backup, and a table that changes
/// between the read and the rename is read again.
fn edit(path: &Path, change: impl Fn(&str) -> Option<String>) -> io::Result<bool> {
    let _lock = atomic::lock(path)?;
    for _ in 0..5 {
        let before = read(path)?;
        let Some(after) = change(&before) else {
            return Ok(false);
        };
        if !before.is_empty() {
            atomic::backup(path, before.as_bytes())?;
        }
        match replace(path, &before, &after, || {}) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            done => return done.map(|()| true),
        }
    }
    Err(io::Error::other("the mount table keeps changing"))
}

/// Append `line` unless the table already has what it would add; true when appended.
pub fn append(path: &Path, line: &str, present: impl Fn(&str) -> bool) -> io::Result<bool> {
    edit(path, |before| {
        let gap = if before.is_empty() || before.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        (!present(before)).then(|| format!("{before}{gap}{line}\n"))
    })
}

/// Give the options field of the rows `ours` picks the text `options` makes of it; every
/// other byte stays. True when the table changed.
pub fn set_options(
    path: &Path,
    ours: impl Fn(&Row) -> bool,
    options: impl Fn(&str) -> String,
) -> io::Result<bool> {
    edit(path, |before| {
        let lines = before.split_inclusive('\n').map(|line| {
            let found = fields(line);
            let mut line = line.to_string();
            if row(&found).is_some_and(|row| ours(&row)) {
                if let Some(&(start, old)) = found.get(3) {
                    line.replace_range(start..start + old.len(), &options(old));
                }
            }
            line
        });
        let after: String = lines.collect();
        (after != before).then_some(after)
    })
}

/// `staged` runs once the new file is on disk, right before the last comparison.
fn replace(path: &Path, before: &str, text: &str, staged: impl FnOnce()) -> io::Result<()> {
    atomic::regular(path)?;
    let old = match std::fs::metadata(path) {
        Ok(metadata) => Some(metadata),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let write = |file: &mut std::fs::File| {
        file.write_all(text.as_bytes())?;
        keep(file, old.as_ref())
    };
    atomic::stage_checked(path, write, || {
        staged();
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

    /// `flock` holds the table's lock in another process, as a second writer would.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_runner_step_waits_for_the_lock_of_another_process() {
        use crate::runner::steps::{execute, Step};
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("fstab");
        std::fs::write(&table, "a /a x\n").unwrap();
        let mut holder = Command::new("flock")
            .arg("-x")
            .arg(dir.path().join("fstab.plangraph-lock"))
            .arg("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // `cat` answers only once `flock` has the lock and started it.
        let mut input = holder.stdin.take().unwrap();
        writeln!(input, "held").unwrap();
        let mut answer = String::new();
        BufReader::new(holder.stdout.take().unwrap())
            .read_line(&mut answer)
            .unwrap();
        let step = Step::EnsureLine {
            path: table.clone(),
            line: "c /c x".into(),
        };
        let refused = execute(&step);
        drop(input);
        holder.wait().unwrap();
        assert!(refused.is_err());
        assert_eq!(read(&table).unwrap(), "a /a x\n");
        execute(&step).unwrap();
        assert_eq!(read(&table).unwrap(), "a /a x\nc /c x\n");
    }

    #[test]
    fn an_edit_after_staging_stops_the_rename() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("fstab");
        std::fs::write(&table, "a /a x\n").unwrap();
        let editor = || std::fs::write(&table, "a /a x\nb /b x\n").unwrap();
        let done = replace(&table, "a /a x\n", "a /a x\nc /c x\n", editor);
        assert_eq!(done.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(read(&table).unwrap(), "a /a x\nb /b x\n");
    }

    #[test]
    fn only_space_and_tab_separate_fields() {
        let table = "LABEL=Data\u{a0}set /mnt/work ext4 defaults 0 2\n";
        let found = rows(table).unwrap();
        assert_eq!(found[0].source, "LABEL=Data\u{a0}set");
        assert_eq!(found[0].target, clean("/mnt/work"));
        let stepping = "LABEL=Data\u{a0}set\t/mnt/../mnt/work ext4\n";
        assert!(rows(stepping).is_err());
    }

    #[test]
    fn only_the_options_of_the_picked_row_change() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("fstab");
        let text = "# a /a x old\n a\t/a   x old 0 2\nb /b x old 0 2";
        std::fs::write(&table, text).unwrap();
        let ours = |row: &Row| row.target == clean("/a");
        assert!(set_options(&table, ours, |_| "new".into()).unwrap());
        let wanted = text.replace("x old 0 2\nb", "x new 0 2\nb");
        assert_eq!(read(&table).unwrap(), wanted);
        assert!(!set_options(&table, ours, |old| old.into()).unwrap());
    }

    #[test]
    fn mount_points_are_compared_cleaned() {
        let found = rows("# x /c\ns /mnt//work/ ext4\n").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target, clean("/mnt/work"));
        assert_eq!(found[0].source, "s");
    }
}
