//! `pass run`: a command runs detached and gives the role one line when it ends.

use super::folder::{self, Folder};
use chrono::Utc;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};

/// How much of the end of a log is read for its last line.
const TAIL: u64 = 16 * 1024;

/// Start the hidden `report` in a process group of its own and return at once.
pub fn start(folder: &Folder, role: &str, name: &str, command: &[String]) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot start the command: {error}");
    folder.create().map_err(failed)?;
    let me = std::env::current_exe().map_err(failed)?;
    Command::new(me)
        .args(["pass", "report", "--dir"])
        .arg(&folder.0)
        .args([role, name])
        .args(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(failed)?;
    Ok(())
}

/// Run the command with its output in a log, then append `HH:MM NAME rc=N LOG | last line`.
pub fn report(folder: &Folder, role: &str, name: &str, command: &[String]) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot report the command: {error}");
    folder.create().map_err(failed)?;
    let log = folder.file(role, &format!("{name}.{}.log", std::process::id()));
    let mut out: File = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&log)
        .map_err(failed)?;
    let status = Command::new(&command[0])
        .args(&command[1..])
        .stdin(Stdio::null())
        .stdout(out.try_clone().map_err(failed)?)
        .stderr(out.try_clone().map_err(failed)?)
        .status();
    let code = match status {
        Ok(status) => status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
        Err(error) => {
            writeln!(out, "cannot run {}: {error}", command[0]).map_err(failed)?;
            127
        }
    };
    let line = format!(
        "{} {name} rc={code} {} | {}",
        folder::clock(Utc::now()),
        log.display(),
        last_line(&log)
    );
    folder::append(&folder.file(role, "events"), &line).map_err(failed)
}

/// The last line of a log, or nothing when it cannot be read.
fn last_line(log: &Path) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = fs::File::open(log)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    folder::one_line(text.lines().last().unwrap_or_default())
}
