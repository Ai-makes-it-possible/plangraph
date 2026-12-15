//! Local writer tick lock and append-only live event log.
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

#[cfg(unix)]
pub(super) fn lock(state: &Path) -> Result<File, String> {
    use std::os::fd::AsRawFd;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state.join("feed.lock"))
        .map_err(|_| "cannot open feeder lock")?;
    // SAFETY: valid owned fd; flock is released when the File drops.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("feeder_already_running".into());
    }
    Ok(file)
}
#[cfg(not(unix))]
pub(super) fn lock(_: &Path) -> Result<File, String> {
    Err("feeder requires Unix locking".into())
}

pub(super) fn append_event(state: &Path, row: &Value) -> std::io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("events.jsonl"))?
        .write_all(format!("{row}\n").as_bytes())
}

/// Routine decisions keep the timer healthy, while adapter failures return exit 2.
pub(super) fn exit_code(row: &Value) -> i32 {
    if row["error"] == true {
        2
    } else {
        0
    }
}

/// Give adapter failures the finding used by feeder oversight.
pub(super) fn raise_no_progress(row: &mut Value) {
    if row["error"] == true {
        row["finding"] = json!("no_progress");
    }
}
