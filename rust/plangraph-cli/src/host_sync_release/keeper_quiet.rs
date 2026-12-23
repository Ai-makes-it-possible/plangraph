//! The quiet guard shared by the running Keeper and the release that restarts it.
//!
//! Each write request holds a shared lock on one file; a restart holds it exclusively.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const STEP: Duration = Duration::from_millis(50);

/// What the running Keeper publishes: its process and the database form it reads live.
#[derive(Serialize, Deserialize)]
pub(crate) struct Marker {
    pub(crate) pid: u32,
    pub(crate) schema: Option<u32>,
}

/// The Keeper's own state directory beside the host-sync one.
pub(super) fn directory(state: &Path) -> PathBuf {
    state.with_file_name("plangraph-keeper")
}

fn marker_path(directory: &Path) -> PathBuf {
    directory.join("keeper-quiet.json")
}

/// Open the lock file that writes and restarts share.
fn gate(directory: &Path) -> io::Result<File> {
    fs::create_dir_all(directory)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(directory.join("keeper-quiet.lock"))
}

/// Say that this process refuses writes while the fence is held.
pub(crate) fn publish(directory: &Path, schema: Option<u32>) -> io::Result<()> {
    let marker = Marker {
        pid: std::process::id(),
        schema,
    };
    fs::create_dir_all(directory)?;
    crate::atomic::stage_replacement(&marker_path(directory), |file| {
        serde_json::to_writer(file, &marker).map_err(io::Error::other)
    })
}

/// Read the running Keeper's published guard, if it has one.
pub(crate) fn marker(directory: &Path) -> Option<Marker> {
    serde_json::from_slice(&fs::read(marker_path(directory)).ok()?).ok()
}

/// Hold a place for one write request; `None` while a restart fences the Keeper.
pub(crate) fn admit(directory: &Path) -> io::Result<Option<File>> {
    let gate = gate(directory)?;
    match gate.try_lock_shared() {
        Ok(()) => Ok(Some(gate)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Wait until no write runs and keep new ones out while the returned file lives.
pub(crate) fn fence(directory: &Path, wait: Duration) -> io::Result<Option<File>> {
    let gate = gate(directory)?;
    let deadline = Instant::now() + wait;
    loop {
        match gate.try_lock() {
            Ok(()) => return Ok(Some(gate)),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(STEP),
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}
